//! Validated declarative UI protocol (`ui.render` / `ui.patch` / `ui.resync`).
//! Keeps a shadow JSON view tree per open view session to enforce frame size,
//! node count, depth, schema/event whitelists, key uniqueness, UTF-8 byte limits,
//! batch op count, and `rev` monotonicity before frames cross to the host TSX renderer.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value as JsonValue};

/// Maximum serialized tree or inbound frame JSON size (256 KiB).
pub(crate) const MAX_TREE_BYTES: usize = 256 * 1024;
/// Maximum number of element + text nodes in one plugin view tree.
pub(crate) const MAX_TREE_NODES: usize = 2000;
/// Maximum tree nesting depth.
pub(crate) const MAX_TREE_DEPTH: usize = 32;
/// Maximum number of patch operations accepted in one `ui.patch` batch.
pub(crate) const MAX_PATCH_OPS: usize = 500;
/// Maximum UTF-8 byte length for any single string prop on a node.
pub(crate) const MAX_STRING_PROP_BYTES: usize = 4096;
/// Maximum UTF-8 byte length for a text child node.
pub(crate) const MAX_TEXT_NODE_BYTES: usize = 16384;
const MAX_HANDLER_ID_BYTES: usize = 128;

const MAX_CONSECUTIVE_RESYNC_REJECTIONS: u8 = 2;

/// Result of validating one outbound UI frame emitted by a plugin view VM.
#[derive(Debug)]
pub(crate) enum FrameOutcome {
    Forward(String),
    Resync {
        expected_rev: u64,
        message: String,
        fatal: bool,
    },
}

/// Per-session validated UI tree and monotonic revision cursor.
pub(crate) struct ValidatedViewState {
    view_id: String,
    rev: u64,
    tree: Option<ShadowTree>,
    reject_streak: u8,
    frontend_resync_streak: u8,
}

impl ValidatedViewState {
    pub(crate) fn new(view_id: String) -> Self {
        Self {
            view_id,
            rev: 0,
            tree: None,
            reject_streak: 0,
            frontend_resync_streak: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn current_rev(&self) -> u64 {
        self.rev
    }

    #[cfg(test)]
    fn tree_json(&self) -> Option<JsonValue> {
        self.tree.as_ref().map(ShadowTree::to_json_value)
    }

    /// Accepts an event when `handler_id` is bound to a live node in the current tree and
    /// `rev` is not from the future.
    ///
    /// `rev` is the host's local revision; it trails [`Self::rev`] while a patch is still
    /// in flight to the frontend, and then `node_id` may already point at a different node
    /// (index paths shift, nodes move). In that case the event is authorized by the
    /// handler binding alone: handler IDs are unique per tree (`duplicate_handlers`), so a
    /// bound handler identifies exactly one node. When `rev` matches, the path must also
    /// resolve and carry that handler.
    ///
    /// `handler_id` is the opaque token the SDK put in `events`, never the host event name
    /// (`onPress` etc.).
    pub(crate) fn validate_event(&self, rev: u64, node_id: &str, handler_id: &str) -> bool {
        if rev > self.rev || handler_id.is_empty() {
            return false;
        }
        let Some(tree) = self.tree.as_ref() else {
            return false;
        };
        if rev < self.rev {
            return tree.is_handler_bound(handler_id);
        }
        let Ok((id, _)) = tree.resolve_node(node_id) else {
            return false;
        };
        tree.node_events(id)
            .is_some_and(|events| events.values().any(|val| val.as_str() == Some(handler_id)))
    }

    pub(crate) fn request_frontend_resync(&mut self) -> FrameOutcome {
        self.frontend_resync_streak = self.frontend_resync_streak.saturating_add(1);
        let fatal = self.frontend_resync_streak >= MAX_CONSECUTIVE_RESYNC_REJECTIONS;
        FrameOutcome::Resync {
            expected_rev: self.rev,
            message: "host renderer failed to apply ui patch".into(),
            fatal,
        }
    }

    pub(crate) fn validate_and_apply(&mut self, raw_json: &str) -> FrameOutcome {
        if raw_json.len() > MAX_TREE_BYTES {
            return self.resync("ui frame exceeds 256 KB limit");
        }
        let Ok(value) = serde_json::from_str::<JsonValue>(raw_json) else {
            return self.resync("invalid ui protocol JSON");
        };
        let JsonValue::Object(obj) = value else {
            return self.resync("ui protocol frame must be an object");
        };
        if obj.get("version").and_then(JsonValue::as_u64) != Some(1) {
            return self.resync("unsupported ui protocol version");
        }
        if obj.get("viewId").and_then(JsonValue::as_str) != Some(self.view_id.as_str()) {
            return self.resync("mismatched ui viewId");
        }
        match obj.get("type").and_then(JsonValue::as_str) {
            Some("ui.render") => self.apply_render(raw_json, obj),
            Some("ui.patch") => self.apply_patch(raw_json, obj),
            _ => self.resync("unsupported ui outbound frame type"),
        }
    }

    fn resync(&mut self, message: impl Into<String>) -> FrameOutcome {
        self.reject_streak = self.reject_streak.saturating_add(1);
        let fatal = self.reject_streak > MAX_CONSECUTIVE_RESYNC_REJECTIONS
            || (self.tree.is_none() && self.reject_streak >= MAX_CONSECUTIVE_RESYNC_REJECTIONS);
        FrameOutcome::Resync {
            expected_rev: self.rev,
            message: message.into(),
            fatal,
        }
    }

    fn apply_render(&mut self, raw_json: &str, mut obj: Map<String, JsonValue>) -> FrameOutcome {
        let Some(rev) = obj.get("rev").and_then(JsonValue::as_u64) else {
            return self.resync("ui.render missing numeric rev");
        };
        if rev <= self.rev {
            return self.resync("ui.render rev is not monotonic");
        }
        let Some(tree_val) = obj.remove("tree") else {
            return self.resync("ui.render missing tree");
        };
        if let Err(reason) = validate_subtree_shape(&tree_val, ValidationBounds::TreeLimits) {
            return self.resync(reason);
        }
        let shadow = ShadowTree::from_json(tree_val);
        if shadow.duplicate_handlers > 0 {
            return self.resync("ui node event handler id is duplicated");
        }
        if shadow.total_bytes() > MAX_TREE_BYTES {
            return self.resync("ui tree exceeds 256 KB limit");
        }
        self.rev = rev;
        self.tree = Some(shadow);
        self.reject_streak = 0;
        FrameOutcome::Forward(raw_json.to_owned())
    }

    fn apply_patch(&mut self, raw_json: &str, mut obj: Map<String, JsonValue>) -> FrameOutcome {
        let Some(base_rev) = obj.get("baseRev").and_then(JsonValue::as_u64) else {
            return self.resync("ui.patch missing baseRev");
        };
        let Some(rev) = obj.get("rev").and_then(JsonValue::as_u64) else {
            return self.resync("ui.patch missing rev");
        };
        if base_rev != self.rev || rev <= base_rev {
            return self.resync("ui.patch revision mismatch");
        }
        let Some(JsonValue::Array(ops)) = obj.remove("ops") else {
            return self.resync("ui.patch missing ops array");
        };
        if ops.len() > MAX_PATCH_OPS {
            return self.resync("ui.patch exceeds 500 ops limit");
        }
        let Some(tree) = self.tree.as_mut() else {
            return self.resync("ui.patch received before initial ui.render");
        };

        if let Err(reason) = tree.apply_ops(ops) {
            return self.resync(reason);
        }

        self.rev = rev;
        self.reject_streak = 0;
        self.frontend_resync_streak = 0;
        FrameOutcome::Forward(raw_json.to_owned())
    }
}

#[derive(Clone, Copy)]
enum ValidationBounds {
    TreeLimits,
    Unbounded,
}

fn validate_subtree_shape(
    node: &JsonValue,
    bounds: ValidationBounds,
) -> std::result::Result<usize, &'static str> {
    let mut total_nodes = 0_usize;
    walk_subtree_shape(node, 1, &mut total_nodes, bounds)
}

fn walk_subtree_shape(
    node: &JsonValue,
    depth: usize,
    total_nodes: &mut usize,
    bounds: ValidationBounds,
) -> std::result::Result<usize, &'static str> {
    if matches!(bounds, ValidationBounds::TreeLimits) && depth > MAX_TREE_DEPTH {
        return Err("ui tree exceeds 32 depth limit");
    }
    *total_nodes += 1;
    if matches!(bounds, ValidationBounds::TreeLimits) && *total_nodes > MAX_TREE_NODES {
        return Err("ui tree exceeds 2000 nodes limit");
    }
    if let Some(text) = node.as_str() {
        if text.len() > MAX_TEXT_NODE_BYTES {
            return Err("ui text node exceeds 16 KB limit");
        }
        return Ok(1);
    }
    let Some(obj) = node.as_object() else {
        return Err("ui node must be an object or string");
    };
    for field in obj.keys() {
        if !matches!(
            field.as_str(),
            "type" | "key" | "props" | "events" | "children"
        ) {
            return Err("ui node contains unknown field");
        }
    }
    let raw_type = obj
        .get("type")
        .and_then(JsonValue::as_str)
        .ok_or("ui node missing string type")?;
    let node_type = whitelisted_type(raw_type).ok_or("ui node has unsupported type")?;
    if let Some(key_val) = obj.get("key") {
        let key = key_val.as_str().ok_or("ui node key must be a string")?;
        if key.is_empty() || key.len() > MAX_STRING_PROP_BYTES {
            return Err("ui node key must be non-empty and within 4 KB");
        }
    }
    if let Some(props) = obj.get("props") {
        let Some(props_obj) = props.as_object() else {
            return Err("ui node props must be an object");
        };
        for (prop_name, value) in props_obj {
            validate_prop(node_type, prop_name, value)?;
        }
    }
    if let Some(events) = obj.get("events") {
        let Some(events_obj) = events.as_object() else {
            return Err("ui node events must be an object");
        };
        validate_events_map(node_type, events_obj)?;
    }
    let mut max_child_height = 0_usize;
    if let Some(children) = obj.get("children") {
        let Some(items) = children.as_array() else {
            return Err("ui node children must be an array");
        };
        let mut sibling_keys = HashSet::new();
        for child in items {
            if node_type == "Text" && !child.is_string() {
                return Err("ui Text node cannot contain component children");
            }
            if let Some(key) = child.get("key").and_then(JsonValue::as_str)
                && !sibling_keys.insert(key)
            {
                return Err("ui node has duplicate sibling key");
            }
            let child_height = walk_subtree_shape(child, depth + 1, total_nodes, bounds)?;
            max_child_height = max_child_height.max(child_height);
        }
    }
    Ok(1 + max_child_height)
}

fn validate_events_map(
    node_type: &str,
    events_obj: &Map<String, JsonValue>,
) -> std::result::Result<(), &'static str> {
    for (event_name, handler_val) in events_obj {
        if !is_allowed_event(node_type, event_name) {
            return Err("ui node contains unsupported event");
        }
        let handler_id = handler_val
            .as_str()
            .ok_or("ui node event handler id must be a string")?;
        if !is_valid_handler_id(handler_id) {
            return Err("ui node event handler id is invalid");
        }
    }
    Ok(())
}

fn whitelisted_type(node_type: &str) -> Option<&'static str> {
    match node_type {
        "Stack" => Some("Stack"),
        "Text" => Some("Text"),
        "Button" => Some("Button"),
        "Input" => Some("Input"),
        "Select" => Some("Select"),
        "Switch" => Some("Switch"),
        "List" => Some("List"),
        "ListItem" => Some("ListItem"),
        "Form" => Some("Form"),
        "Field" => Some("Field"),
        "Badge" => Some("Badge"),
        "Progress" => Some("Progress"),
        "Divider" => Some("Divider"),
        _ => None,
    }
}

fn is_allowed_event(node_type: &str, event_name: &str) -> bool {
    matches!(
        (node_type, event_name),
        ("Button" | "ListItem", "onPress")
            | ("Input", "onChange" | "onSubmit")
            | ("Select" | "Switch", "onChange")
            | ("Form", "onSubmit")
    )
}

fn is_valid_handler_id(handler_id: &str) -> bool {
    !handler_id.is_empty()
        && handler_id.len() <= MAX_HANDLER_ID_BYTES
        && !handler_id
            .bytes()
            .any(|b| b == b'/' || b.is_ascii_control() || b.is_ascii_whitespace())
}

fn validate_string_prop(value: &JsonValue) -> std::result::Result<(), &'static str> {
    let text = value.as_str().ok_or("ui node prop must be a string")?;
    if text.len() > MAX_STRING_PROP_BYTES {
        return Err("ui node string prop exceeds 4 KB limit");
    }
    Ok(())
}

fn validate_enum_prop(
    value: &JsonValue,
    allowed: &[&str],
) -> std::result::Result<(), &'static str> {
    let text = value.as_str().ok_or("ui node prop must be a string")?;
    if allowed.contains(&text) {
        Ok(())
    } else {
        Err("ui node prop has invalid enum value")
    }
}

fn validate_select_options(value: &JsonValue) -> std::result::Result<(), &'static str> {
    let items = value
        .as_array()
        .ok_or("Select options prop must be an array")?;
    for item in items {
        let obj = item
            .as_object()
            .ok_or("Select option item must be an object")?;
        for key in obj.keys() {
            if key != "value" && key != "label" {
                return Err("Select option contains unknown field");
            }
        }
        validate_string_prop(obj.get("value").ok_or("Select option missing value")?)?;
        validate_string_prop(obj.get("label").ok_or("Select option missing label")?)?;
    }
    Ok(())
}

fn validate_prop(
    node_type: &str,
    prop_name: &str,
    value: &JsonValue,
) -> std::result::Result<(), &'static str> {
    match (node_type, prop_name) {
        ("Button", "label" | "testID")
        | ("Input", "value" | "placeholder" | "name" | "testID")
        | ("Select", "value" | "label" | "name" | "testID")
        | ("Switch", "label" | "name" | "testID")
        | ("List", "emptyText")
        | ("ListItem", "title" | "subtitle" | "accessory")
        | ("Field", "label" | "hint" | "error")
        | ("Badge" | "Progress", "label") => validate_string_prop(value),

        ("Stack", "direction") => validate_enum_prop(value, &["row", "column"]),
        ("Stack" | "Form", "gap") => validate_enum_prop(value, &["none", "xs", "sm", "md", "lg"]),
        ("Stack", "align") => validate_enum_prop(value, &["start", "center", "end", "stretch"]),
        ("Stack", "justify") => validate_enum_prop(value, &["start", "center", "end", "between"]),
        ("Stack", "padding") => validate_enum_prop(value, &["none", "sm", "md", "lg"]),
        ("Stack", "surface") => validate_enum_prop(value, &["none", "card", "inset"]),
        ("Text", "variant") => validate_enum_prop(value, &["body", "caption", "title", "mono"]),
        ("Text", "tone") => validate_enum_prop(
            value,
            &["default", "muted", "success", "warning", "destructive"],
        ),
        ("Text", "role") => validate_enum_prop(value, &["header", "alert"]),
        ("Button", "variant") => validate_enum_prop(value, &["primary", "secondary", "ghost"]),
        ("Button", "size") => validate_enum_prop(value, &["sm", "md"]),
        ("Input", "keyboardType") => validate_enum_prop(value, &["default", "url"]),
        ("Badge", "tone") => validate_enum_prop(value, &["neutral", "success", "warning"]),
        ("Divider", "orientation") => validate_enum_prop(value, &["horizontal", "vertical"]),

        ("Stack", "wrap")
        | ("Text", "selectable")
        | ("Button", "disabled" | "loading" | "submit")
        | ("Input", "secret" | "disabled")
        | ("Select" | "ListItem", "disabled")
        | ("Switch", "value" | "disabled") => {
            if value.is_boolean() {
                Ok(())
            } else {
                Err("ui node prop must be a boolean")
            }
        }

        ("Progress", "value") => {
            if value.as_f64().is_some() {
                Ok(())
            } else {
                Err("Progress value prop must be a finite number")
            }
        }

        ("Select", "options") => validate_select_options(value),

        _ => Err("ui node contains unsupported prop"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NodeId(usize);

struct SizedMap {
    map: Map<String, JsonValue>,
    bytes: usize,
}

impl SizedMap {
    fn new(map: Map<String, JsonValue>) -> Self {
        let bytes = json_byte_len(&map);
        Self { map, bytes }
    }
}

#[derive(Clone, Copy)]
enum HandlerDelta {
    Add,
    Remove,
}

#[derive(Clone, Copy)]
enum ChildrenPresence {
    Absent,
    Present,
}

enum FieldRestore {
    Keep,
    Set(Option<SizedMap>),
}

enum NodeKind {
    Text(String),
    Element(ElementNode),
}

struct ElementNode {
    node_type: &'static str,
    key: Option<String>,
    props: Option<SizedMap>,
    events: Option<SizedMap>,
    children: Option<Vec<NodeId>>,
    key_index: HashMap<String, NodeId>,
}

struct NodeSlot {
    parent: Option<NodeId>,
    kind: NodeKind,
    own_bytes: usize,
    subtree_bytes: usize,
    subtree_nodes: usize,
}

struct NodeArena {
    slots: Vec<Option<NodeSlot>>,
    free: Vec<usize>,
}

impl NodeArena {
    fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
        }
    }

    fn alloc(&mut self, slot: NodeSlot) -> NodeId {
        if let Some(idx) = self.free.pop() {
            self.slots[idx] = Some(slot);
            NodeId(idx)
        } else {
            let idx = self.slots.len();
            self.slots.push(Some(slot));
            NodeId(idx)
        }
    }

    fn slot(&self, id: NodeId) -> &NodeSlot {
        self.slots[id.0].as_ref().expect("valid node id in arena")
    }

    fn slot_mut(&mut self, id: NodeId) -> &mut NodeSlot {
        self.slots[id.0].as_mut().expect("valid node id in arena")
    }

    fn free_subtree(&mut self, root: NodeId) {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Some(slot) = self.slots[id.0].take() else {
                continue;
            };
            self.free.push(id.0);
            if let NodeKind::Element(elem) = slot.kind
                && let Some(children) = elem.children
            {
                stack.extend(children);
            }
        }
    }
}

enum UndoEntry {
    Update {
        target: NodeId,
        prev_props: FieldRestore,
        prev_events: FieldRestore,
    },
    Text {
        target: NodeId,
        prev_text: String,
        prev_bytes: usize,
    },
    Insert {
        parent: NodeId,
        index: usize,
        child: NodeId,
        nodes: usize,
    },
    Remove {
        parent: NodeId,
        index: usize,
        child: NodeId,
        nodes: usize,
    },
    InitChildren {
        parent: NodeId,
    },
    Attach {
        parent: NodeId,
        index: usize,
        child: NodeId,
    },
    Detach {
        parent: NodeId,
        index: usize,
        child: NodeId,
    },
}

struct ShadowTree {
    arena: NodeArena,
    root: NodeId,
    total_nodes: usize,
    handler_counts: HashMap<String, usize>,
    duplicate_handlers: usize,
}

impl ShadowTree {
    fn from_json(tree_val: JsonValue) -> Self {
        let mut tree = Self {
            arena: NodeArena::new(),
            root: NodeId(0),
            total_nodes: 0,
            handler_counts: HashMap::new(),
            duplicate_handlers: 0,
        };
        let root = tree.build_subtree(None, tree_val);
        tree.root = root;
        tree.total_nodes = tree.arena.slot(root).subtree_nodes;
        tree
    }

    fn total_bytes(&self) -> usize {
        self.arena.slot(self.root).subtree_bytes
    }

    fn node_events(&self, id: NodeId) -> Option<&Map<String, JsonValue>> {
        match &self.arena.slot(id).kind {
            NodeKind::Element(elem) => elem.events.as_ref().map(|sized| &sized.map),
            NodeKind::Text(_) => None,
        }
    }

    /// Whether `handler_id` is bound on any live node.
    ///
    /// Handler IDs are unique per tree (`duplicate_handlers`), so a binding identifies
    /// exactly one node even when the caller's path no longer resolves.
    fn is_handler_bound(&self, handler_id: &str) -> bool {
        self.handler_counts.contains_key(handler_id)
    }

    fn node_key(&self, id: NodeId) -> Option<&str> {
        match &self.arena.slot(id).kind {
            NodeKind::Element(elem) => elem.key.as_deref(),
            NodeKind::Text(_) => None,
        }
    }

    fn is_leaf(&self, id: NodeId) -> bool {
        match &self.arena.slot(id).kind {
            NodeKind::Text(_) => true,
            NodeKind::Element(elem) => elem.children.as_ref().is_none_or(Vec::is_empty),
        }
    }

    fn build_subtree(&mut self, parent: Option<NodeId>, node: JsonValue) -> NodeId {
        match node {
            JsonValue::String(text) => {
                let own_bytes = json_byte_len(&text);
                self.arena.alloc(NodeSlot {
                    parent,
                    kind: NodeKind::Text(text),
                    own_bytes,
                    subtree_bytes: own_bytes,
                    subtree_nodes: 1,
                })
            }
            JsonValue::Object(mut obj) => {
                let raw_type = obj
                    .get("type")
                    .and_then(JsonValue::as_str)
                    .unwrap_or_default();
                let node_type = whitelisted_type(raw_type).unwrap_or("Stack");
                let key = match obj.remove("key") {
                    Some(JsonValue::String(k)) => Some(k),
                    _ => None,
                };
                let props = match obj.remove("props") {
                    Some(JsonValue::Object(m)) => Some(SizedMap::new(m)),
                    _ => None,
                };
                let events = match obj.remove("events") {
                    Some(JsonValue::Object(m)) => Some(SizedMap::new(m)),
                    _ => None,
                };
                if let Some(events_sized) = &events {
                    for val in events_sized.map.values() {
                        if let Some(handler_id) = val.as_str() {
                            self.add_handler(handler_id);
                        }
                    }
                }
                let raw_children = match obj.remove("children") {
                    Some(JsonValue::Array(arr)) => Some(arr),
                    _ => None,
                };
                let own_bytes = compute_element_own_bytes(
                    node_type,
                    key.as_deref(),
                    props.as_ref().map(|s| s.bytes),
                    events.as_ref().map(|s| s.bytes),
                    if raw_children.is_some() {
                        ChildrenPresence::Present
                    } else {
                        ChildrenPresence::Absent
                    },
                );
                let id = self.arena.alloc(NodeSlot {
                    parent,
                    kind: NodeKind::Element(ElementNode {
                        node_type,
                        key,
                        props,
                        events,
                        children: None,
                        key_index: HashMap::new(),
                    }),
                    own_bytes,
                    subtree_bytes: own_bytes,
                    subtree_nodes: 1,
                });
                if let Some(items) = raw_children {
                    let mut child_ids = Vec::with_capacity(items.len());
                    let mut key_index = HashMap::new();
                    let mut children_bytes = 0_usize;
                    let mut children_nodes = 0_usize;
                    for item in items {
                        let child_id = self.build_subtree(Some(id), item);
                        let child_slot = self.arena.slot(child_id);
                        children_bytes += child_slot.subtree_bytes;
                        children_nodes += child_slot.subtree_nodes;
                        if let NodeKind::Element(child_elem) = &child_slot.kind
                            && let Some(child_key) = &child_elem.key
                        {
                            key_index.insert(child_key.clone(), child_id);
                        }
                        child_ids.push(child_id);
                    }
                    let comma_bytes = child_ids.len().saturating_sub(1);
                    let slot = self.arena.slot_mut(id);
                    slot.subtree_bytes = own_bytes + children_bytes + comma_bytes;
                    slot.subtree_nodes = 1 + children_nodes;
                    if let NodeKind::Element(elem) = &mut slot.kind {
                        elem.children = Some(child_ids);
                        elem.key_index = key_index;
                    }
                }
                id
            }
            _ => unreachable!("validate_subtree_shape ensures node is string or object"),
        }
    }

    fn add_handler(&mut self, handler_id: &str) {
        if let Some(count) = self.handler_counts.get_mut(handler_id) {
            *count += 1;
            if *count == 2 {
                self.duplicate_handlers += 1;
            }
        } else {
            self.handler_counts.insert(handler_id.to_owned(), 1);
        }
    }

    fn remove_handler(&mut self, handler_id: &str) {
        if let Some(count) = self.handler_counts.get_mut(handler_id) {
            if *count == 2 {
                self.duplicate_handlers -= 1;
            }
            *count -= 1;
            if *count == 0 {
                self.handler_counts.remove(handler_id);
            }
        }
    }

    fn register_subtree_handlers(&mut self, root: NodeId, delta: HandlerDelta) {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let NodeKind::Element(elem) = &self.arena.slot(id).kind {
                if let Some(events) = &elem.events {
                    for val in events.map.values() {
                        if let Some(handler_id) = val.as_str() {
                            if let Some(count) = self.handler_counts.get_mut(handler_id) {
                                match delta {
                                    HandlerDelta::Add => {
                                        *count += 1;
                                        if *count == 2 {
                                            self.duplicate_handlers += 1;
                                        }
                                    }
                                    HandlerDelta::Remove => {
                                        if *count == 2 {
                                            self.duplicate_handlers -= 1;
                                        }
                                        *count -= 1;
                                        if *count == 0 {
                                            self.handler_counts.remove(handler_id);
                                        }
                                    }
                                }
                            } else if matches!(delta, HandlerDelta::Add) {
                                self.handler_counts.insert(handler_id.to_owned(), 1);
                            }
                        }
                    }
                }
                if let Some(children) = &elem.children {
                    stack.extend(children.iter().copied());
                }
            }
        }
    }

    fn adjust_ancestors(
        &mut self,
        mut cursor: Option<NodeId>,
        bytes_delta: (usize, usize),
        nodes_delta: (usize, usize),
    ) {
        let (old_bytes, new_bytes) = bytes_delta;
        let (old_nodes, new_nodes) = nodes_delta;
        if old_bytes == new_bytes && old_nodes == new_nodes {
            return;
        }
        while let Some(id) = cursor {
            let slot = self.arena.slot_mut(id);
            if new_bytes >= old_bytes {
                slot.subtree_bytes += new_bytes - old_bytes;
            } else {
                slot.subtree_bytes -= old_bytes - new_bytes;
            }
            if new_nodes >= old_nodes {
                slot.subtree_nodes += new_nodes - old_nodes;
            } else {
                slot.subtree_nodes -= old_nodes - new_nodes;
            }
            cursor = slot.parent;
        }
    }

    fn resolve_node(&self, path: &str) -> std::result::Result<(NodeId, usize), &'static str> {
        if path == "root" {
            return Ok((self.root, 1));
        }
        let rest = path
            .strip_prefix("root/")
            .ok_or("ui patch path must start with root")?;
        let mut cursor = self.root;
        let mut depth = 1_usize;
        for seg in rest.split('/') {
            let (_, child_id) = self.resolve_child_fast(cursor, seg)?;
            cursor = child_id;
            depth += 1;
        }
        Ok((cursor, depth))
    }

    fn resolve_child_fast(
        &self,
        parent_id: NodeId,
        seg: &str,
    ) -> std::result::Result<(Option<usize>, NodeId), &'static str> {
        let NodeKind::Element(elem) = &self.arena.slot(parent_id).kind else {
            return Err("ui patch path traverses non-container");
        };
        let Some(children) = elem.children.as_deref() else {
            return Err("ui patch path traverses non-container");
        };
        if !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit()) {
            let idx = seg
                .parse::<usize>()
                .map_err(|_| "ui patch path segment not found")?;
            let Some(&child_id) = children.get(idx) else {
                return Err("ui patch child index out of bounds");
            };
            if let NodeKind::Element(child_elem) = &self.arena.slot(child_id).kind
                && child_elem.key.is_some()
            {
                return Err("ui patch index segment targets keyed child");
            }
            return Ok((Some(idx), child_id));
        }
        let decoded = decode_path_segment(seg)?;
        let child_id = elem
            .key_index
            .get(decoded.as_ref())
            .copied()
            .ok_or("ui patch path segment not found")?;
        Ok((None, child_id))
    }

    fn resolve_child_with_index(
        &self,
        parent_id: NodeId,
        seg: &str,
    ) -> std::result::Result<(usize, NodeId), &'static str> {
        let (maybe_idx, child_id) = self.resolve_child_fast(parent_id, seg)?;
        if let Some(idx) = maybe_idx {
            return Ok((idx, child_id));
        }
        let NodeKind::Element(elem) = &self.arena.slot(parent_id).kind else {
            return Err("ui patch path traverses non-container");
        };
        let children = elem
            .children
            .as_deref()
            .ok_or("ui patch path traverses non-container")?;
        let idx = children
            .iter()
            .position(|&id| id == child_id)
            .ok_or("ui patch path segment not found")?;
        Ok((idx, child_id))
    }

    fn update_element(
        &mut self,
        target_id: NodeId,
        next_props: FieldRestore,
        next_events: FieldRestore,
        journal: &mut Vec<UndoEntry>,
    ) {
        let (prev_props, prev_events) =
            self.swap_element_fields(target_id, next_props, next_events);
        journal.push(UndoEntry::Update {
            target: target_id,
            prev_props,
            prev_events,
        });
    }

    fn swap_element_fields(
        &mut self,
        target_id: NodeId,
        next_props: FieldRestore,
        next_events: FieldRestore,
    ) -> (FieldRestore, FieldRestore) {
        let mut removed_handlers: Vec<String> = Vec::new();
        let mut added_handlers: Vec<String> = Vec::new();

        let (old_own, new_own, prev_props, prev_events) = {
            let slot = self.arena.slot_mut(target_id);
            let old_own = slot.own_bytes;
            let NodeKind::Element(elem) = &mut slot.kind else {
                unreachable!("caller verified element node");
            };

            let prev_props = match next_props {
                FieldRestore::Keep => FieldRestore::Keep,
                FieldRestore::Set(new_props) => {
                    FieldRestore::Set(std::mem::replace(&mut elem.props, new_props))
                }
            };

            let prev_events = match next_events {
                FieldRestore::Keep => FieldRestore::Keep,
                FieldRestore::Set(new_events) => {
                    if let Some(old) = &elem.events {
                        for val in old.map.values() {
                            if let Some(h) = val.as_str() {
                                removed_handlers.push(h.to_owned());
                            }
                        }
                    }
                    if let Some(next) = &new_events {
                        for val in next.map.values() {
                            if let Some(h) = val.as_str() {
                                added_handlers.push(h.to_owned());
                            }
                        }
                    }
                    FieldRestore::Set(std::mem::replace(&mut elem.events, new_events))
                }
            };

            let new_own = compute_element_own_bytes(
                elem.node_type,
                elem.key.as_deref(),
                elem.props.as_ref().map(|s| s.bytes),
                elem.events.as_ref().map(|s| s.bytes),
                if elem.children.is_some() {
                    ChildrenPresence::Present
                } else {
                    ChildrenPresence::Absent
                },
            );
            slot.own_bytes = new_own;
            (old_own, new_own, prev_props, prev_events)
        };

        for h in &removed_handlers {
            self.remove_handler(h);
        }
        for h in &added_handlers {
            self.add_handler(h);
        }
        self.adjust_ancestors(Some(target_id), (old_own, new_own), (0, 0));
        (prev_props, prev_events)
    }

    fn update_text(&mut self, target_id: NodeId, next_text: String, journal: &mut Vec<UndoEntry>) {
        let next_bytes = json_byte_len(&next_text);
        let (prev_text, prev_bytes) = {
            let slot = self.arena.slot_mut(target_id);
            let prev_bytes = slot.own_bytes;
            slot.own_bytes = next_bytes;
            let NodeKind::Text(text) = &mut slot.kind else {
                unreachable!("caller verified text node");
            };
            let prev_text = std::mem::replace(text, next_text);
            (prev_text, prev_bytes)
        };
        self.adjust_ancestors(Some(target_id), (prev_bytes, next_bytes), (0, 0));
        journal.push(UndoEntry::Text {
            target: target_id,
            prev_text,
            prev_bytes,
        });
    }

    fn init_children(&mut self, parent_id: NodeId) {
        let old_own = {
            let slot = self.arena.slot_mut(parent_id);
            let old_own = slot.own_bytes;
            let NodeKind::Element(elem) = &mut slot.kind else {
                unreachable!("caller verified element node");
            };
            elem.children = Some(Vec::new());
            slot.own_bytes = old_own + 14;
            old_own
        };
        self.adjust_ancestors(Some(parent_id), (old_own, old_own + 14), (0, 0));
    }

    fn deinit_children(&mut self, parent_id: NodeId) {
        let old_own = {
            let slot = self.arena.slot_mut(parent_id);
            let old_own = slot.own_bytes;
            let NodeKind::Element(elem) = &mut slot.kind else {
                unreachable!("caller verified element node");
            };
            elem.children = None;
            slot.own_bytes = old_own - 14;
            old_own
        };
        self.adjust_ancestors(Some(parent_id), (old_own, old_own - 14), (0, 0));
    }

    fn attach_child_clamped(
        &mut self,
        parent_id: NodeId,
        requested_index: usize,
        child_id: NodeId,
    ) -> usize {
        let len = match &self.arena.slot(parent_id).kind {
            NodeKind::Element(elem) => elem.children.as_ref().map_or(0, Vec::len),
            NodeKind::Text(_) => unreachable!("caller verified element node"),
        };
        let clamped = requested_index.min(len);
        self.attach_child_exact(parent_id, clamped, child_id);
        clamped
    }

    fn attach_child_exact(&mut self, parent_id: NodeId, index: usize, child_id: NodeId) {
        let (child_bytes, child_nodes, child_key) = {
            let child_slot = self.arena.slot_mut(child_id);
            child_slot.parent = Some(parent_id);
            let key = match &child_slot.kind {
                NodeKind::Element(elem) => elem.key.clone(),
                NodeKind::Text(_) => None,
            };
            (child_slot.subtree_bytes, child_slot.subtree_nodes, key)
        };
        let old_len = {
            let NodeKind::Element(parent_elem) = &mut self.arena.slot_mut(parent_id).kind else {
                unreachable!("caller verified element node");
            };
            let children = parent_elem
                .children
                .as_mut()
                .expect("parent children initialized");
            let old_len = children.len();
            children.insert(index, child_id);
            if let Some(key) = child_key {
                parent_elem.key_index.insert(key, child_id);
            }
            old_len
        };
        let added_bytes = if old_len == 0 {
            child_bytes
        } else {
            1 + child_bytes
        };
        self.adjust_ancestors(Some(parent_id), (0, added_bytes), (0, child_nodes));
    }

    fn detach_child(&mut self, parent_id: NodeId, index: usize, child_id: NodeId) {
        let (child_bytes, child_nodes, child_key) = {
            let child_slot = self.arena.slot_mut(child_id);
            child_slot.parent = None;
            let key = match &child_slot.kind {
                NodeKind::Element(elem) => elem.key.as_deref(),
                NodeKind::Text(_) => None,
            };
            (
                child_slot.subtree_bytes,
                child_slot.subtree_nodes,
                key.map(str::to_owned),
            )
        };
        let new_len = {
            let NodeKind::Element(parent_elem) = &mut self.arena.slot_mut(parent_id).kind else {
                unreachable!("caller verified element node");
            };
            let children = parent_elem
                .children
                .as_mut()
                .expect("parent children initialized");
            let removed = children.remove(index);
            debug_assert_eq!(removed, child_id, "detached child must match expected id");
            if let Some(key) = child_key {
                parent_elem.key_index.remove(&key);
            }
            children.len()
        };
        let removed_bytes = if new_len == 0 {
            child_bytes
        } else {
            1 + child_bytes
        };
        self.adjust_ancestors(Some(parent_id), (removed_bytes, 0), (child_nodes, 0));
    }

    fn insert_new_subtree(
        &mut self,
        parent_id: NodeId,
        requested_index: usize,
        node_val: JsonValue,
        journal: &mut Vec<UndoEntry>,
    ) {
        let child_id = self.build_subtree(Some(parent_id), node_val);
        let nodes = self.arena.slot(child_id).subtree_nodes;
        self.total_nodes += nodes;
        let attached_idx = self.attach_child_clamped(parent_id, requested_index, child_id);
        journal.push(UndoEntry::Insert {
            parent: parent_id,
            index: attached_idx,
            child: child_id,
            nodes,
        });
    }

    fn remove_existing_subtree(
        &mut self,
        parent_id: NodeId,
        child_idx: usize,
        child_id: NodeId,
        journal: &mut Vec<UndoEntry>,
    ) {
        let nodes = self.arena.slot(child_id).subtree_nodes;
        self.detach_child(parent_id, child_idx, child_id);
        self.total_nodes -= nodes;
        self.register_subtree_handlers(child_id, HandlerDelta::Remove);
        journal.push(UndoEntry::Remove {
            parent: parent_id,
            index: child_idx,
            child: child_id,
            nodes,
        });
    }

    fn apply_ops(&mut self, ops: Vec<JsonValue>) -> std::result::Result<(), &'static str> {
        let mut journal = Vec::with_capacity(ops.len());
        let mut maybe_too_deep = false;
        for op in ops {
            if let Err(reason) = apply_single_op(self, op, &mut journal, &mut maybe_too_deep) {
                self.rollback(journal);
                return Err(reason);
            }
        }
        if self.total_nodes > MAX_TREE_NODES {
            self.rollback(journal);
            return Err("ui tree exceeds 2000 nodes limit");
        }
        if self.total_bytes() > MAX_TREE_BYTES {
            self.rollback(journal);
            return Err("patched ui tree exceeds 256 KB limit");
        }
        if self.duplicate_handlers > 0 {
            self.rollback(journal);
            return Err("ui node event handler id is duplicated");
        }
        if maybe_too_deep && self.max_depth() > MAX_TREE_DEPTH {
            self.rollback(journal);
            return Err("ui tree exceeds 32 depth limit");
        }
        self.finalize_journal(journal);
        Ok(())
    }

    fn rollback(&mut self, journal: Vec<UndoEntry>) {
        for entry in journal.into_iter().rev() {
            match entry {
                UndoEntry::Update {
                    target,
                    prev_props,
                    prev_events,
                } => {
                    self.swap_element_fields(target, prev_props, prev_events);
                }
                UndoEntry::Text {
                    target,
                    prev_text,
                    prev_bytes,
                } => self.undo_update_text(target, prev_text, prev_bytes),
                UndoEntry::Insert {
                    parent,
                    index,
                    child,
                    nodes,
                } => {
                    self.detach_child(parent, index, child);
                    self.total_nodes -= nodes;
                    self.register_subtree_handlers(child, HandlerDelta::Remove);
                    self.arena.free_subtree(child);
                }
                UndoEntry::Remove {
                    parent,
                    index,
                    child,
                    nodes,
                } => {
                    self.total_nodes += nodes;
                    self.register_subtree_handlers(child, HandlerDelta::Add);
                    self.attach_child_exact(parent, index, child);
                }
                UndoEntry::InitChildren { parent } => self.deinit_children(parent),
                UndoEntry::Attach {
                    parent,
                    index,
                    child,
                } => self.detach_child(parent, index, child),
                UndoEntry::Detach {
                    parent,
                    index,
                    child,
                } => self.attach_child_exact(parent, index, child),
            }
        }
    }

    fn undo_update_text(&mut self, target_id: NodeId, prev_text: String, prev_bytes: usize) {
        let cur_bytes = {
            let slot = self.arena.slot_mut(target_id);
            let cur_bytes = slot.own_bytes;
            slot.own_bytes = prev_bytes;
            let NodeKind::Text(text) = &mut slot.kind else {
                unreachable!("caller verified text node");
            };
            *text = prev_text;
            cur_bytes
        };
        self.adjust_ancestors(Some(target_id), (cur_bytes, prev_bytes), (0, 0));
    }

    fn finalize_journal(&mut self, journal: Vec<UndoEntry>) {
        for entry in journal {
            if let UndoEntry::Remove { child, .. } = entry {
                self.arena.free_subtree(child);
            }
        }
    }

    fn max_depth(&self) -> usize {
        fn walk(arena: &NodeArena, id: NodeId, depth: usize) -> usize {
            let NodeKind::Element(elem) = &arena.slot(id).kind else {
                return depth;
            };
            let Some(children) = &elem.children else {
                return depth;
            };
            let mut best = depth;
            for &child in children {
                best = best.max(walk(arena, child, depth + 1));
            }
            best
        }
        walk(&self.arena, self.root, 1)
    }

    #[cfg(test)]
    fn to_json_value(&self) -> JsonValue {
        fn build(arena: &NodeArena, id: NodeId) -> JsonValue {
            match &arena.slot(id).kind {
                NodeKind::Text(text) => JsonValue::String(text.clone()),
                NodeKind::Element(elem) => {
                    let mut map = Map::new();
                    map.insert("type".into(), JsonValue::String(elem.node_type.to_owned()));
                    if let Some(key) = &elem.key {
                        map.insert("key".into(), JsonValue::String(key.clone()));
                    }
                    if let Some(props) = &elem.props {
                        map.insert("props".into(), JsonValue::Object(props.map.clone()));
                    }
                    if let Some(events) = &elem.events {
                        map.insert("events".into(), JsonValue::Object(events.map.clone()));
                    }
                    if let Some(children) = &elem.children {
                        let items = children.iter().map(|&child| build(arena, child)).collect();
                        map.insert("children".into(), JsonValue::Array(items));
                    }
                    JsonValue::Object(map)
                }
            }
        }
        build(&self.arena, self.root)
    }
}

struct ByteCounter(usize);

impl std::io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn json_byte_len<T: serde::Serialize>(value: &T) -> usize {
    let mut counter = ByteCounter(0);
    // `ByteCounter::write` never fails, and `serde_json` types are always serializable.
    let _ = serde_json::to_writer(&mut counter, value);
    counter.0
}

fn compute_element_own_bytes(
    node_type: &str,
    key: Option<&str>,
    props_bytes: Option<usize>,
    events_bytes: Option<usize>,
    children_presence: ChildrenPresence,
) -> usize {
    // `{"type":"<type>"}` = 11 + node_type.len()
    let mut bytes = 11 + node_type.len();
    if let Some(k) = key {
        bytes += 7 + json_byte_len(&k);
    }
    if let Some(p) = props_bytes {
        bytes += 9 + p;
    }
    if let Some(e) = events_bytes {
        bytes += 10 + e;
    }
    if matches!(children_presence, ChildrenPresence::Present) {
        bytes += 14;
    }
    bytes
}

fn apply_single_op(
    tree: &mut ShadowTree,
    raw_op: JsonValue,
    journal: &mut Vec<UndoEntry>,
    maybe_too_deep: &mut bool,
) -> std::result::Result<(), &'static str> {
    let JsonValue::Object(mut op_obj) = raw_op else {
        return Err("ui patch op must be an object");
    };
    match op_obj.get("op").and_then(JsonValue::as_str) {
        Some("update") => apply_update_op(tree, &mut op_obj, journal),
        Some("insert") => apply_insert_op(tree, &mut op_obj, journal, maybe_too_deep),
        Some("remove") => apply_remove_op(tree, &op_obj, journal),
        Some("move") => apply_move_op(tree, &op_obj, journal, maybe_too_deep),
        Some("text") => apply_text_op(tree, &op_obj, journal),
        _ => Err("unsupported ui patch op"),
    }
}

fn apply_update_op(
    tree: &mut ShadowTree,
    op_obj: &mut Map<String, JsonValue>,
    journal: &mut Vec<UndoEntry>,
) -> std::result::Result<(), &'static str> {
    for key in op_obj.keys() {
        if !matches!(key.as_str(), "op" | "path" | "props" | "events") {
            return Err("update op contains unknown field");
        }
    }
    let path = op_obj
        .get("path")
        .and_then(JsonValue::as_str)
        .ok_or("update op missing path")?;
    let (target_id, _) = tree.resolve_node(path)?;
    let node_type = match &tree.arena.slot(target_id).kind {
        NodeKind::Element(elem) => elem.node_type,
        NodeKind::Text(_) => return Err("update target is not a node"),
    };

    let next_props = match op_obj.remove("props") {
        Some(JsonValue::Object(map)) => {
            for (prop_name, value) in &map {
                validate_prop(node_type, prop_name, value)?;
            }
            FieldRestore::Set(Some(SizedMap::new(map)))
        }
        Some(_) => return Err("update props must be an object"),
        None => FieldRestore::Keep,
    };

    let next_events = match op_obj.remove("events") {
        Some(JsonValue::Object(map)) => {
            validate_events_map(node_type, &map)?;
            FieldRestore::Set(Some(SizedMap::new(map)))
        }
        Some(_) => return Err("update events must be an object"),
        None => FieldRestore::Keep,
    };

    if matches!(next_props, FieldRestore::Keep) && matches!(next_events, FieldRestore::Keep) {
        return Ok(());
    }

    tree.update_element(target_id, next_props, next_events, journal);
    Ok(())
}

fn apply_insert_op(
    tree: &mut ShadowTree,
    op_obj: &mut Map<String, JsonValue>,
    journal: &mut Vec<UndoEntry>,
    maybe_too_deep: &mut bool,
) -> std::result::Result<(), &'static str> {
    for key in op_obj.keys() {
        if !matches!(key.as_str(), "op" | "parentPath" | "index" | "node") {
            return Err("insert op contains unknown field");
        }
    }
    let parent_path = op_obj
        .get("parentPath")
        .and_then(JsonValue::as_str)
        .ok_or("insert op missing parentPath")?;
    let index = op_obj
        .get("index")
        .and_then(JsonValue::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or("insert op missing numeric index")?;
    let (parent_id, parent_depth) = tree.resolve_node(parent_path)?;
    let (has_children, duplicate_key) = {
        let NodeKind::Element(elem) = &tree.arena.slot(parent_id).kind else {
            return Err("ui container node must be an object");
        };
        let node_val = op_obj.get("node").ok_or("insert op missing node")?;
        if elem.node_type == "Text" && !node_val.is_string() {
            return Err("ui Text node cannot contain component children");
        }
        let height = validate_subtree_shape(node_val, ValidationBounds::Unbounded)?;
        let dup = node_val
            .get("key")
            .and_then(JsonValue::as_str)
            .is_some_and(|k| elem.key_index.contains_key(k));
        if parent_depth + height > MAX_TREE_DEPTH {
            *maybe_too_deep = true;
        }
        (elem.children.is_some(), dup)
    };
    if duplicate_key {
        return Err("ui node has duplicate sibling key");
    }
    let node_val = op_obj.remove("node").ok_or("insert op missing node")?;
    if !has_children {
        tree.init_children(parent_id);
        journal.push(UndoEntry::InitChildren { parent: parent_id });
    }
    tree.insert_new_subtree(parent_id, index, node_val, journal);
    Ok(())
}

fn apply_remove_op(
    tree: &mut ShadowTree,
    op_obj: &Map<String, JsonValue>,
    journal: &mut Vec<UndoEntry>,
) -> std::result::Result<(), &'static str> {
    for key in op_obj.keys() {
        if !matches!(key.as_str(), "op" | "path") {
            return Err("remove op contains unknown field");
        }
    }
    let path = op_obj
        .get("path")
        .and_then(JsonValue::as_str)
        .ok_or("remove op missing path")?;
    let (parent_path, child_seg) = split_parent_path(path).ok_or("cannot remove root node")?;
    let (parent_id, _) = tree.resolve_node(parent_path)?;
    let (child_idx, child_id) = tree.resolve_child_with_index(parent_id, child_seg)?;
    tree.remove_existing_subtree(parent_id, child_idx, child_id, journal);
    Ok(())
}

fn apply_move_op(
    tree: &mut ShadowTree,
    op_obj: &Map<String, JsonValue>,
    journal: &mut Vec<UndoEntry>,
    maybe_too_deep: &mut bool,
) -> std::result::Result<(), &'static str> {
    for key in op_obj.keys() {
        if !matches!(key.as_str(), "op" | "path" | "toParentPath" | "toIndex") {
            return Err("move op contains unknown field");
        }
    }
    let path = op_obj
        .get("path")
        .and_then(JsonValue::as_str)
        .ok_or("move op missing path")?;
    let to_parent_path = op_obj
        .get("toParentPath")
        .and_then(JsonValue::as_str)
        .ok_or("move op missing toParentPath")?;
    let to_index = op_obj
        .get("toIndex")
        .and_then(JsonValue::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or("move op missing numeric toIndex")?;
    let (from_parent_path, child_seg) = split_parent_path(path).ok_or("cannot move root node")?;
    let (from_parent_id, from_parent_depth) = tree.resolve_node(from_parent_path)?;
    let (from_idx, child_id) = tree.resolve_child_with_index(from_parent_id, child_seg)?;

    tree.detach_child(from_parent_id, from_idx, child_id);
    journal.push(UndoEntry::Detach {
        parent: from_parent_id,
        index: from_idx,
        child: child_id,
    });

    let (to_parent_id, to_parent_depth) = tree.resolve_node(to_parent_path)?;
    let (to_has_children, duplicate_key) = match &tree.arena.slot(to_parent_id).kind {
        NodeKind::Element(elem) => {
            if elem.node_type == "Text"
                && !matches!(tree.arena.slot(child_id).kind, NodeKind::Text(_))
            {
                return Err("ui Text node cannot contain component children");
            }
            let dup = tree
                .node_key(child_id)
                .is_some_and(|k| elem.key_index.contains_key(k));
            (elem.children.is_some(), dup)
        }
        NodeKind::Text(_) => return Err("ui container node must be an object"),
    };
    if duplicate_key {
        return Err("ui node has duplicate sibling key");
    }
    if !to_has_children {
        tree.init_children(to_parent_id);
        journal.push(UndoEntry::InitChildren {
            parent: to_parent_id,
        });
    }
    let attached_idx = tree.attach_child_clamped(to_parent_id, to_index, child_id);
    journal.push(UndoEntry::Attach {
        parent: to_parent_id,
        index: attached_idx,
        child: child_id,
    });

    if to_parent_depth > from_parent_depth
        && (!tree.is_leaf(child_id) || to_parent_depth + 1 > MAX_TREE_DEPTH)
    {
        *maybe_too_deep = true;
    }
    Ok(())
}

fn apply_text_op(
    tree: &mut ShadowTree,
    op_obj: &Map<String, JsonValue>,
    journal: &mut Vec<UndoEntry>,
) -> std::result::Result<(), &'static str> {
    for key in op_obj.keys() {
        if !matches!(key.as_str(), "op" | "path" | "value") {
            return Err("text op contains unknown field");
        }
    }
    let path = op_obj
        .get("path")
        .and_then(JsonValue::as_str)
        .ok_or("text op missing path")?;
    let value = op_obj
        .get("value")
        .and_then(JsonValue::as_str)
        .ok_or("text op missing string value")?;
    if value.len() > MAX_TEXT_NODE_BYTES {
        return Err("ui text node exceeds 16 KB limit");
    }
    let (target_id, _) = tree.resolve_node(path)?;
    if !matches!(tree.arena.slot(target_id).kind, NodeKind::Text(_)) {
        return Err("text target is not a text node");
    }
    tree.update_text(target_id, value.to_owned(), journal);
    Ok(())
}

fn split_parent_path(path: &str) -> Option<(&str, &str)> {
    let idx = path.rfind('/')?;
    let parent = &path[..idx];
    let seg = &path[idx + 1..];
    if parent.is_empty() || seg.is_empty() {
        return None;
    }
    Some((parent, seg))
}

fn decode_path_segment(seg: &str) -> std::result::Result<Cow<'_, str>, &'static str> {
    if seg.is_empty() {
        return Err("ui patch path segment is empty");
    }
    if !seg.as_bytes().contains(&b'%') {
        return Ok(Cow::Borrowed(seg));
    }
    let bytes = seg.as_bytes();
    let mut out = String::with_capacity(seg.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            let ch = seg[i..]
                .chars()
                .next()
                .ok_or("ui patch path segment invalid UTF-8")?;
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let hex = seg
            .get(i + 1..i + 3)
            .ok_or("ui patch path segment has invalid escape")?;
        if hex.eq_ignore_ascii_case("25") {
            out.push('%');
        } else if hex.eq_ignore_ascii_case("2f") {
            out.push('/');
        } else {
            let hb = hex.as_bytes();
            if hb[0] == b'3' && hb[1].is_ascii_digit() {
                out.push(char::from(b'0' + (hb[1] - b'0')));
            } else {
                return Err("ui patch path segment has unsupported escape");
            }
        }
        i += 3;
    }
    Ok(Cow::Owned(out))
}

#[cfg(test)]
mod tests;
