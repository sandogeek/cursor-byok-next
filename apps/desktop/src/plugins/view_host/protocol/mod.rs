//! Validated declarative UI protocol (`ui.render` only).
//!
//! Schema, limits, node types, props and events come from the unique source
//! `packages/plugin-ui/src/protocol-schema.json`. A shadow of the last accepted
//! tree is kept only to authorize `ui.event` handler IDs.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Map, Value as JsonValue};

const SCHEMA_JSON: &str =
    include_str!("../../../../../../packages/plugin-ui/src/protocol-schema.json");
const MAX_HANDLER_ID_BYTES: usize = 128;
const MAX_CONSECUTIVE_REJECTIONS: u8 = 2;

#[cfg(test)]
/// Maximum serialized tree or inbound frame JSON size (256 KiB).
pub(crate) const MAX_TREE_BYTES: usize = 256 * 1024;
#[cfg(test)]
/// Maximum number of element + text nodes in one plugin view tree.
pub(crate) const MAX_TREE_NODES: usize = 2000;
#[cfg(test)]
/// Maximum tree nesting depth.
pub(crate) const MAX_TREE_DEPTH: usize = 32;
#[cfg(test)]
/// Maximum UTF-8 byte length for any single string prop on a node.
pub(crate) const MAX_STRING_PROP_BYTES: usize = 4096;
#[cfg(test)]
/// Maximum UTF-8 byte length for a text child node.
pub(crate) const MAX_TEXT_NODE_BYTES: usize = 16384;

/// Result of validating one outbound UI frame emitted by a plugin view VM.
#[derive(Debug)]
pub(crate) enum FrameOutcome {
    Forward(String),
    Reject { message: String, fatal: bool },
}

#[derive(Debug, Deserialize)]
struct ProtocolSchema {
    limits: SchemaLimits,
    nodes: HashMap<String, NodeSchema>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_field_names,
    reason = "JSON schema keys are the max* limits from protocol-schema.json"
)]
struct SchemaLimits {
    max_string_prop_bytes: usize,
    max_text_node_bytes: usize,
    max_tree_bytes: usize,
    max_tree_nodes: usize,
    max_tree_depth: usize,
}

#[derive(Debug, Deserialize)]
struct NodeSchema {
    #[serde(default)]
    events: HashSet<String>,
    #[serde(default)]
    props: HashMap<String, PropSchema>,
}

#[derive(Debug, Deserialize)]
struct PropSchema {
    kind: String,
    #[serde(default)]
    values: Vec<String>,
}

fn schema() -> &'static ProtocolSchema {
    static SCHEMA: OnceLock<ProtocolSchema> = OnceLock::new();
    SCHEMA
        .get_or_init(|| serde_json::from_str(SCHEMA_JSON).expect("protocol-schema.json must parse"))
}

/// Per-session validated UI tree and monotonic revision cursor.
pub(crate) struct ValidatedViewState {
    view_id: String,
    rev: u64,
    /// `handler_id` → encoded node path (`root/...`) in the last accepted tree.
    handlers: HashMap<String, String>,
    has_tree: bool,
    reject_streak: u8,
}

impl ValidatedViewState {
    pub(crate) fn new(view_id: String) -> Self {
        Self {
            view_id,
            rev: 0,
            handlers: HashMap::new(),
            has_tree: false,
            reject_streak: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn current_rev(&self) -> u64 {
        self.rev
    }

    /// Accepts an event when `handler_id` is bound in the current tree and
    /// `rev` is not from the future.
    ///
    /// `rev` is the host's local revision; it trails [`Self::rev`] while a
    /// later render is still in flight to the frontend. In that case the event
    /// is authorized by the handler binding alone: handler IDs are unique per
    /// tree, so a bound handler identifies exactly one node. When `rev` matches,
    /// the path must also match the node that currently owns the handler.
    pub(crate) fn validate_event(&self, rev: u64, node_id: &str, handler_id: &str) -> bool {
        if rev > self.rev || handler_id.is_empty() {
            return false;
        }
        let Some(bound_path) = self.handlers.get(handler_id) else {
            return false;
        };
        if rev < self.rev {
            return true;
        }
        bound_path == node_id
    }

    pub(crate) fn validate_and_apply(&mut self, raw_json: &str) -> FrameOutcome {
        if raw_json.len() > schema().limits.max_tree_bytes {
            return self.reject("ui frame exceeds 256 KB limit");
        }
        let Ok(value) = serde_json::from_str::<JsonValue>(raw_json) else {
            return self.reject("invalid ui protocol JSON");
        };
        let JsonValue::Object(obj) = value else {
            return self.reject("ui protocol frame must be an object");
        };
        if obj.get("version").and_then(JsonValue::as_u64) != Some(1) {
            return self.reject("unsupported ui protocol version");
        }
        if obj.get("viewId").and_then(JsonValue::as_str) != Some(self.view_id.as_str()) {
            return self.reject("mismatched ui viewId");
        }
        match obj.get("type").and_then(JsonValue::as_str) {
            Some("ui.render") => self.apply_render(raw_json, obj),
            _ => self.reject("unsupported ui outbound frame type"),
        }
    }

    fn reject(&mut self, message: impl Into<String>) -> FrameOutcome {
        self.reject_streak = self.reject_streak.saturating_add(1);
        let fatal = self.reject_streak > MAX_CONSECUTIVE_REJECTIONS
            || (!self.has_tree && self.reject_streak >= MAX_CONSECUTIVE_REJECTIONS);
        FrameOutcome::Reject {
            message: message.into(),
            fatal,
        }
    }

    fn apply_render(&mut self, raw_json: &str, mut obj: Map<String, JsonValue>) -> FrameOutcome {
        let Some(rev) = obj.get("rev").and_then(JsonValue::as_u64) else {
            return self.reject("ui.render missing numeric rev");
        };
        if rev <= self.rev {
            return self.reject("ui.render rev is not monotonic");
        }
        let Some(tree_val) = obj.remove("tree") else {
            return self.reject("ui.render missing tree");
        };
        let mut handlers = HashMap::new();
        if let Err(reason) = validate_tree(&tree_val, &mut handlers) {
            return self.reject(reason);
        }
        self.rev = rev;
        self.handlers = handlers;
        self.has_tree = true;
        self.reject_streak = 0;
        FrameOutcome::Forward(raw_json.to_owned())
    }
}

fn validate_tree(
    tree: &JsonValue,
    handlers: &mut HashMap<String, String>,
) -> std::result::Result<(), &'static str> {
    let limits = &schema().limits;
    let serialized = json_byte_len(tree);
    if serialized > limits.max_tree_bytes {
        return Err("ui tree exceeds 256 KB limit");
    }
    let mut total_nodes = 0_usize;
    walk_node(tree, "root", 1, &mut total_nodes, handlers)
}

fn walk_node(
    node: &JsonValue,
    path: &str,
    depth: usize,
    total_nodes: &mut usize,
    handlers: &mut HashMap<String, String>,
) -> std::result::Result<(), &'static str> {
    let limits = &schema().limits;
    if depth > limits.max_tree_depth {
        return Err("ui tree exceeds 32 depth limit");
    }
    *total_nodes += 1;
    if *total_nodes > limits.max_tree_nodes {
        return Err("ui tree exceeds 2000 nodes limit");
    }
    if let Some(text) = node.as_str() {
        if text.len() > limits.max_text_node_bytes {
            return Err("ui text node exceeds 16 KB limit");
        }
        return Ok(());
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
    let node_schema = schema()
        .nodes
        .get(raw_type)
        .ok_or("ui node has unsupported type")?;
    if let Some(key_val) = obj.get("key") {
        let key = key_val.as_str().ok_or("ui node key must be a string")?;
        if key.is_empty() || key.len() > limits.max_string_prop_bytes {
            return Err("ui node key must be non-empty and within 4 KB");
        }
    }
    if let Some(props) = obj.get("props") {
        let Some(props_obj) = props.as_object() else {
            return Err("ui node props must be an object");
        };
        for (prop_name, value) in props_obj {
            validate_prop(node_schema, prop_name, value)?;
        }
    }
    if let Some(events) = obj.get("events") {
        let Some(events_obj) = events.as_object() else {
            return Err("ui node events must be an object");
        };
        for (event_name, handler_val) in events_obj {
            if !node_schema.events.contains(event_name) {
                return Err("ui node contains unsupported event");
            }
            let handler_id = handler_val
                .as_str()
                .ok_or("ui node event handler id must be a string")?;
            if !is_valid_handler_id(handler_id) {
                return Err("ui node event handler id is invalid");
            }
            if handlers
                .insert(handler_id.to_owned(), path.to_owned())
                .is_some()
            {
                return Err("ui node event handler id is duplicated");
            }
        }
    }
    if let Some(children) = obj.get("children") {
        let Some(items) = children.as_array() else {
            return Err("ui node children must be an array");
        };
        if raw_type == "Text" && items.iter().any(|child| !child.is_string()) {
            return Err("ui Text node cannot contain component children");
        }
        let mut sibling_keys = HashSet::new();
        for (index, child) in items.iter().enumerate() {
            if let Some(key) = child.get("key").and_then(JsonValue::as_str) {
                if !sibling_keys.insert(key) {
                    return Err("ui node has duplicate sibling key");
                }
                let child_path = format!("{path}/{}", encode_path_segment(key));
                walk_node(child, &child_path, depth + 1, total_nodes, handlers)?;
            } else {
                let child_path = format!("{path}/{index}");
                walk_node(child, &child_path, depth + 1, total_nodes, handlers)?;
            }
        }
    }
    Ok(())
}

fn validate_prop(
    node_schema: &NodeSchema,
    prop_name: &str,
    value: &JsonValue,
) -> std::result::Result<(), &'static str> {
    let Some(prop) = node_schema.props.get(prop_name) else {
        return Err("ui node contains unsupported prop");
    };
    match prop.kind.as_str() {
        "string" => validate_string_prop(value),
        "boolean" => {
            if value.is_boolean() {
                Ok(())
            } else {
                Err("ui node prop must be a boolean")
            }
        }
        "number" => {
            if value.as_f64().is_some() {
                Ok(())
            } else {
                Err("Progress value prop must be a finite number")
            }
        }
        "enum" => {
            let text = value.as_str().ok_or("ui node prop must be a string")?;
            if prop.values.iter().any(|allowed| allowed == text) {
                Ok(())
            } else {
                Err("ui node prop has invalid enum value")
            }
        }
        "selectOptions" => validate_select_options(value),
        _ => Err("ui node contains unsupported prop"),
    }
}

fn validate_string_prop(value: &JsonValue) -> std::result::Result<(), &'static str> {
    let text = value.as_str().ok_or("ui node prop must be a string")?;
    if text.len() > schema().limits.max_string_prop_bytes {
        return Err("ui node string prop exceeds 4 KB limit");
    }
    Ok(())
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

fn is_valid_handler_id(handler_id: &str) -> bool {
    !handler_id.is_empty()
        && handler_id.len() <= MAX_HANDLER_ID_BYTES
        && !handler_id
            .bytes()
            .any(|b| b == b'/' || b.is_ascii_control() || b.is_ascii_whitespace())
}

fn encode_path_segment(key: &str) -> String {
    let escaped = key.replace('%', "%25").replace('/', "%2F");
    if !escaped.is_empty() && escaped.bytes().all(|b| b.is_ascii_digit()) {
        let first = escaped.as_bytes()[0];
        format!(
            "%3{digit}{rest}",
            digit = char::from(first),
            rest = &escaped[1..]
        )
    } else {
        escaped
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

fn json_byte_len(value: &JsonValue) -> usize {
    let mut counter = ByteCounter(0);
    let _ = serde_json::to_writer(&mut counter, value);
    counter.0
}

#[cfg(test)]
mod tests;
