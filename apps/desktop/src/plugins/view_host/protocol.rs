//! Validated declarative UI protocol (`ui.render` / `ui.patch` / `ui.resync`).
//! Keeps a shadow JSON view tree per open view session to enforce frame size,
//! node count, depth, string prop length, batch op count, and `rev` monotonicity
//! before frames cross to the host TSX renderer.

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
    tree: Option<JsonValue>,
    reject_streak: u8,
}

impl ValidatedViewState {
    pub(crate) fn new(view_id: String) -> Self {
        Self {
            view_id,
            rev: 0,
            tree: None,
            reject_streak: 0,
        }
    }

    pub(crate) fn current_rev(&self) -> u64 {
        self.rev
    }

    pub(crate) fn validate_and_apply(&mut self, raw_json: &str) -> FrameOutcome {
        if raw_json.len() > MAX_TREE_BYTES {
            return self.resync("ui frame exceeds 256 KB limit");
        }
        let Ok(value) = serde_json::from_str::<JsonValue>(raw_json) else {
            return self.resync("invalid ui protocol JSON");
        };
        let Some(obj) = value.as_object() else {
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

    fn apply_render(&mut self, raw_json: &str, obj: &Map<String, JsonValue>) -> FrameOutcome {
        let Some(rev) = obj.get("rev").and_then(JsonValue::as_u64) else {
            return self.resync("ui.render missing numeric rev");
        };
        if rev <= self.rev {
            return self.resync("ui.render rev is not monotonic");
        }
        let Some(tree) = obj.get("tree") else {
            return self.resync("ui.render missing tree");
        };
        if let Err(reason) = validate_tree(tree) {
            return self.resync(reason);
        }
        self.rev = rev;
        self.tree = Some(tree.clone());
        self.reject_streak = 0;
        FrameOutcome::Forward(raw_json.to_owned())
    }

    fn apply_patch(&mut self, raw_json: &str, obj: &Map<String, JsonValue>) -> FrameOutcome {
        let Some(base_rev) = obj.get("baseRev").and_then(JsonValue::as_u64) else {
            return self.resync("ui.patch missing baseRev");
        };
        let Some(rev) = obj.get("rev").and_then(JsonValue::as_u64) else {
            return self.resync("ui.patch missing rev");
        };
        if base_rev != self.rev || rev <= base_rev {
            return self.resync("ui.patch revision mismatch");
        }
        let Some(ops) = obj.get("ops").and_then(JsonValue::as_array) else {
            return self.resync("ui.patch missing ops array");
        };
        if ops.len() > MAX_PATCH_OPS {
            return self.resync("ui.patch exceeds 500 ops limit");
        }
        let Some(current_tree) = self.tree.as_ref() else {
            return self.resync("ui.patch received before initial ui.render");
        };

        let mut next_tree = current_tree.clone();
        for op in ops {
            if let Err(reason) = apply_single_op(&mut next_tree, op) {
                return self.resync(reason);
            }
        }
        if let Err(reason) = validate_tree(&next_tree) {
            return self.resync(reason);
        }
        let serialized_len = serde_json::to_vec(&next_tree).map_or(usize::MAX, |bytes| bytes.len());
        if serialized_len > MAX_TREE_BYTES {
            return self.resync("patched ui tree exceeds 256 KB limit");
        }

        self.rev = rev;
        self.tree = Some(next_tree);
        self.reject_streak = 0;
        FrameOutcome::Forward(raw_json.to_owned())
    }
}

fn validate_tree(node: &JsonValue) -> std::result::Result<(), &'static str> {
    let serialized = serde_json::to_vec(node).map_err(|_| "tree is not serializable JSON")?;
    if serialized.len() > MAX_TREE_BYTES {
        return Err("ui tree exceeds 256 KB limit");
    }
    let mut total_nodes = 0_usize;
    walk_tree(node, 1, &mut total_nodes)
}

fn walk_tree(
    node: &JsonValue,
    depth: usize,
    total_nodes: &mut usize,
) -> std::result::Result<(), &'static str> {
    if depth > MAX_TREE_DEPTH {
        return Err("ui tree exceeds 32 depth limit");
    }
    *total_nodes += 1;
    if *total_nodes > MAX_TREE_NODES {
        return Err("ui tree exceeds 2000 nodes limit");
    }
    if node.is_string() {
        return Ok(());
    }
    let Some(obj) = node.as_object() else {
        return Err("ui node must be an object or string");
    };
    if !obj.get("type").is_some_and(JsonValue::is_string) {
        return Err("ui node missing string type");
    }
    if let Some(props) = obj.get("props") {
        let Some(props_obj) = props.as_object() else {
            return Err("ui node props must be an object");
        };
        for value in props_obj.values() {
            if let Some(text) = value.as_str()
                && text.len() > MAX_STRING_PROP_BYTES
            {
                return Err("ui node string prop exceeds 4 KB limit");
            }
        }
    }
    if let Some(children) = obj.get("children") {
        let Some(items) = children.as_array() else {
            return Err("ui node children must be an array");
        };
        for child in items {
            walk_tree(child, depth + 1, total_nodes)?;
        }
    }
    Ok(())
}

fn apply_single_op(
    root: &mut JsonValue,
    raw_op: &JsonValue,
) -> std::result::Result<(), &'static str> {
    let Some(op_obj) = raw_op.as_object() else {
        return Err("ui patch op must be an object");
    };
    match op_obj.get("op").and_then(JsonValue::as_str) {
        Some("update") => apply_update_op(root, op_obj),
        Some("insert") => apply_insert_op(root, op_obj),
        Some("remove") => apply_remove_op(root, op_obj),
        Some("move") => apply_move_op(root, op_obj),
        Some("text") => apply_text_op(root, op_obj),
        _ => Err("unsupported ui patch op"),
    }
}

fn apply_update_op(
    root: &mut JsonValue,
    op_obj: &Map<String, JsonValue>,
) -> std::result::Result<(), &'static str> {
    let path = op_obj
        .get("path")
        .and_then(JsonValue::as_str)
        .ok_or("update op missing path")?;
    let target = resolve_node_mut(root, path)?;
    let Some(target_obj) = target.as_object_mut() else {
        return Err("update target is not a node");
    };
    if let Some(props) = op_obj.get("props") {
        if !props.is_object() {
            return Err("update props must be an object");
        }
        target_obj.insert("props".into(), props.clone());
    }
    if let Some(events) = op_obj.get("events") {
        if !events.is_object() {
            return Err("update events must be an object");
        }
        target_obj.insert("events".into(), events.clone());
    }
    Ok(())
}

fn apply_insert_op(
    root: &mut JsonValue,
    op_obj: &Map<String, JsonValue>,
) -> std::result::Result<(), &'static str> {
    let parent_path = op_obj
        .get("parentPath")
        .and_then(JsonValue::as_str)
        .ok_or("insert op missing parentPath")?;
    let index = op_obj
        .get("index")
        .and_then(JsonValue::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or("insert op missing numeric index")?;
    let node = op_obj.get("node").ok_or("insert op missing node")?.clone();
    let parent = resolve_node_mut(root, parent_path)?;
    let children = ensure_children_mut(parent)?;
    let clamped = index.min(children.len());
    children.insert(clamped, node);
    Ok(())
}

fn apply_remove_op(
    root: &mut JsonValue,
    op_obj: &Map<String, JsonValue>,
) -> std::result::Result<(), &'static str> {
    let path = op_obj
        .get("path")
        .and_then(JsonValue::as_str)
        .ok_or("remove op missing path")?;
    let (parent_path, child_seg) = split_parent_path(path).ok_or("cannot remove root node")?;
    let parent = resolve_node_mut(root, parent_path)?;
    let children = ensure_children_mut(parent)?;
    let idx = resolve_child_index(children, child_seg)?;
    children.remove(idx);
    Ok(())
}

fn apply_move_op(
    root: &mut JsonValue,
    op_obj: &Map<String, JsonValue>,
) -> std::result::Result<(), &'static str> {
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
    let moved = {
        let from_parent = resolve_node_mut(root, from_parent_path)?;
        let children = ensure_children_mut(from_parent)?;
        let idx = resolve_child_index(children, child_seg)?;
        children.remove(idx)
    };
    let to_parent = resolve_node_mut(root, to_parent_path)?;
    let children = ensure_children_mut(to_parent)?;
    let clamped = to_index.min(children.len());
    children.insert(clamped, moved);
    Ok(())
}

fn apply_text_op(
    root: &mut JsonValue,
    op_obj: &Map<String, JsonValue>,
) -> std::result::Result<(), &'static str> {
    let path = op_obj
        .get("path")
        .and_then(JsonValue::as_str)
        .ok_or("text op missing path")?;
    let value = op_obj
        .get("value")
        .and_then(JsonValue::as_str)
        .ok_or("text op missing string value")?;
    let target = resolve_node_mut(root, path)?;
    if !target.is_string() {
        return Err("text target is not a text node");
    }
    *target = JsonValue::String(value.to_owned());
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

fn resolve_node_mut<'a>(
    root: &'a mut JsonValue,
    path: &str,
) -> std::result::Result<&'a mut JsonValue, &'static str> {
    if path == "root" {
        return Ok(root);
    }
    let rest = path
        .strip_prefix("root/")
        .ok_or("ui patch path must start with root")?;
    let mut cursor = root;
    for seg in rest.split('/') {
        let Some(children) = cursor.get_mut("children").and_then(JsonValue::as_array_mut) else {
            return Err("ui patch path traverses non-container");
        };
        let idx = resolve_child_index(children, seg)?;
        cursor = &mut children[idx];
    }
    Ok(cursor)
}

fn resolve_child_index(
    children: &[JsonValue],
    seg: &str,
) -> std::result::Result<usize, &'static str> {
    if let Some(pos) = children
        .iter()
        .position(|child| child.get("key").and_then(JsonValue::as_str) == Some(seg))
    {
        return Ok(pos);
    }
    let idx = seg
        .parse::<usize>()
        .map_err(|_| "ui patch path segment not found")?;
    if idx < children.len() {
        Ok(idx)
    } else {
        Err("ui patch child index out of bounds")
    }
}

fn ensure_children_mut(
    node: &mut JsonValue,
) -> std::result::Result<&mut Vec<JsonValue>, &'static str> {
    let Some(obj) = node.as_object_mut() else {
        return Err("ui container node must be an object");
    };
    if !obj.contains_key("children") {
        obj.insert("children".into(), JsonValue::Array(Vec::new()));
    }
    obj.get_mut("children")
        .and_then(JsonValue::as_array_mut)
        .ok_or("ui node children must be an array")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_monotonic_render_and_patch_and_rejects_stale_or_oversized() {
        let mut state = ValidatedViewState::new("overview".into());
        let initial = json!({
            "type": "ui.render",
            "version": 1,
            "viewId": "overview",
            "rev": 1,
            "tree": {
                "type": "Stack",
                "children": [
                    { "type": "Text", "key": "title", "children": ["Hello"] }
                ]
            }
        });
        assert!(matches!(
            state.validate_and_apply(&initial.to_string()),
            FrameOutcome::Forward(_)
        ));
        assert_eq!(state.current_rev(), 1);

        // Stale baseRev triggers resync without advancing rev
        let stale_patch = json!({
            "type": "ui.patch",
            "version": 1,
            "viewId": "overview",
            "baseRev": 99,
            "rev": 100,
            "ops": [{ "op": "text", "path": "root/title/0", "value": "Updated" }]
        });
        match state.validate_and_apply(&stale_patch.to_string()) {
            FrameOutcome::Resync {
                expected_rev,
                fatal,
                ..
            } => {
                assert_eq!(expected_rev, 1);
                assert!(!fatal);
            }
            FrameOutcome::Forward(_) => panic!("stale patch must be rejected"),
        }

        // Too many ops triggers resync
        let too_many_ops: Vec<_> = (0..=MAX_PATCH_OPS)
            .map(|i| json!({ "op": "text", "path": "root/title/0", "value": format!("v{i}") }))
            .collect();
        let huge_batch = json!({
            "type": "ui.patch",
            "version": 1,
            "viewId": "overview",
            "baseRev": 1,
            "rev": 2,
            "ops": too_many_ops
        });
        assert!(matches!(
            state.validate_and_apply(&huge_batch.to_string()),
            FrameOutcome::Resync {
                expected_rev: 1,
                ..
            }
        ));

        // Valid patch advances rev
        let valid_patch = json!({
            "type": "ui.patch",
            "version": 1,
            "viewId": "overview",
            "baseRev": 1,
            "rev": 2,
            "ops": [{ "op": "text", "path": "root/title/0", "value": "World" }]
        });
        assert!(matches!(
            state.validate_and_apply(&valid_patch.to_string()),
            FrameOutcome::Forward(_)
        ));
        assert_eq!(state.current_rev(), 2);
    }

    #[test]
    fn partial_update_preserves_omitted_props_and_events() {
        let mut state = ValidatedViewState::new("overview".into());
        let initial = json!({
            "type": "ui.render",
            "version": 1,
            "viewId": "overview",
            "rev": 1,
            "tree": {
                "type": "Stack",
                "children": [
                    {
                        "type": "Button",
                        "key": "save",
                        "props": { "label": "Save", "disabled": true },
                        "events": { "onPress": "h_save" }
                    }
                ]
            }
        });
        assert!(matches!(
            state.validate_and_apply(&initial.to_string()),
            FrameOutcome::Forward(_)
        ));

        let props_only_patch = json!({
            "type": "ui.patch",
            "version": 1,
            "viewId": "overview",
            "baseRev": 1,
            "rev": 2,
            "ops": [{
                "op": "update",
                "path": "root/save",
                "props": { "label": "Save", "disabled": false }
            }]
        });
        assert!(matches!(
            state.validate_and_apply(&props_only_patch.to_string()),
            FrameOutcome::Forward(_)
        ));
        let save_node = &state.tree.as_ref().unwrap()["children"][0];
        assert_eq!(save_node["props"]["disabled"], false);
        assert_eq!(save_node["events"]["onPress"], "h_save");

        let events_only_patch = json!({
            "type": "ui.patch",
            "version": 1,
            "viewId": "overview",
            "baseRev": 2,
            "rev": 3,
            "ops": [{
                "op": "update",
                "path": "root/save",
                "events": { "onPress": "h_save_v2" }
            }]
        });
        assert!(matches!(
            state.validate_and_apply(&events_only_patch.to_string()),
            FrameOutcome::Forward(_)
        ));
        let save_node = &state.tree.as_ref().unwrap()["children"][0];
        assert_eq!(save_node["props"]["label"], "Save");
        assert_eq!(save_node["props"]["disabled"], false);
        assert_eq!(save_node["events"]["onPress"], "h_save_v2");
    }

    #[test]
    fn enforces_tree_depth_node_count_prop_size_and_byte_size_limits() {
        let mut state = ValidatedViewState::new("main".into());

        // Depth > 32
        let mut deep = json!({ "type": "Text", "children": ["leaf"] });
        for _ in 0..34 {
            deep = json!({ "type": "Stack", "children": [deep] });
        }
        let deep_render = json!({
            "type": "ui.render",
            "version": 1,
            "viewId": "main",
            "rev": 1,
            "tree": deep
        });
        assert!(matches!(
            state.validate_and_apply(&deep_render.to_string()),
            FrameOutcome::Resync {
                expected_rev: 0,
                ..
            }
        ));

        // Nodes > 2000
        let children: Vec<_> = (0..2001).map(|_| json!({ "type": "Divider" })).collect();
        let wide_render = json!({
            "type": "ui.render",
            "version": 1,
            "viewId": "main",
            "rev": 2,
            "tree": { "type": "Stack", "children": children }
        });
        assert!(matches!(
            state.validate_and_apply(&wide_render.to_string()),
            FrameOutcome::Resync {
                expected_rev: 0,
                ..
            }
        ));

        // String prop > 4 KB
        let huge_prop = "x".repeat(MAX_STRING_PROP_BYTES + 1);
        let long_prop_render = json!({
            "type": "ui.render",
            "version": 1,
            "viewId": "main",
            "rev": 3,
            "tree": { "type": "Button", "props": { "label": huge_prop } }
        });
        assert!(matches!(
            state.validate_and_apply(&long_prop_render.to_string()),
            FrameOutcome::Resync {
                expected_rev: 0,
                ..
            }
        ));

        // Total frame > 256 KB
        let blob = "a".repeat(260 * 1024);
        let oversized_frame = json!({
            "type": "ui.render",
            "version": 1,
            "viewId": "main",
            "rev": 4,
            "tree": { "type": "Text", "children": [blob] }
        });
        assert!(matches!(
            state.validate_and_apply(&oversized_frame.to_string()),
            FrameOutcome::Resync {
                expected_rev: 0,
                ..
            }
        ));
    }
}
