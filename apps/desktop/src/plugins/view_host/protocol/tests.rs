use super::*;
use serde_json::json;

#[test]
fn schema_limits_match_published_constants() {
    let limits = &schema().limits;
    assert_eq!(limits.max_tree_bytes, MAX_TREE_BYTES);
    assert_eq!(limits.max_tree_nodes, MAX_TREE_NODES);
    assert_eq!(limits.max_tree_depth, MAX_TREE_DEPTH);
    assert_eq!(limits.max_string_prop_bytes, MAX_STRING_PROP_BYTES);
    assert_eq!(limits.max_text_node_bytes, MAX_TEXT_NODE_BYTES);
    assert_eq!(schema().nodes.len(), 13);
}

#[test]
fn accepts_monotonic_render_and_rejects_stale_or_unsupported_frames() {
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

    let stale_render = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "overview",
        "rev": 1,
        "tree": { "type": "Text", "children": ["nope"] }
    });
    assert!(matches!(
        state.validate_and_apply(&stale_render.to_string()),
        FrameOutcome::Reject { fatal: false, .. }
    ));

    let patch = json!({
        "type": "ui.patch",
        "version": 1,
        "viewId": "overview",
        "baseRev": 1,
        "rev": 2,
        "ops": []
    });
    assert!(matches!(
        state.validate_and_apply(&patch.to_string()),
        FrameOutcome::Reject { .. }
    ));

    let next = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "overview",
        "rev": 2,
        "tree": {
            "type": "Stack",
            "children": [
                { "type": "Text", "key": "title", "children": ["World"] }
            ]
        }
    });
    assert!(matches!(
        state.validate_and_apply(&next.to_string()),
        FrameOutcome::Forward(_)
    ));
    assert_eq!(state.current_rev(), 2);
}

#[test]
fn enforces_tree_depth_node_count_prop_size_and_byte_size_limits() {
    let mut state = ValidatedViewState::new("main".into());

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
        FrameOutcome::Reject { .. }
    ));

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
        FrameOutcome::Reject { .. }
    ));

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
        FrameOutcome::Reject { .. }
    ));

    let huge_text = "中".repeat(5500);
    let long_text_render = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "main",
        "rev": 4,
        "tree": { "type": "Text", "children": [huge_text] }
    });
    assert!(matches!(
        state.validate_and_apply(&long_text_render.to_string()),
        FrameOutcome::Reject { .. }
    ));

    let chunk = "a".repeat(14 * 1024);
    let big_children: Vec<_> = (0..20)
        .map(|_| json!({ "type": "Text", "children": [chunk.clone()] }))
        .collect();
    let oversized_frame = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "main",
        "rev": 5,
        "tree": { "type": "Stack", "children": big_children }
    });
    assert!(matches!(
        state.validate_and_apply(&oversized_frame.to_string()),
        FrameOutcome::Reject { .. }
    ));
}

#[test]
fn shared_fixtures_enforce_schema_and_utf8_limits() {
    let raw =
        include_str!("../../../../../../packages/plugin-ui/test/fixtures/protocol-cases.json");
    let fixtures: JsonValue = serde_json::from_str(raw).expect("shared fixtures parse");

    for case in fixtures["validTrees"].as_array().unwrap() {
        let mut state = ValidatedViewState::new("main".into());
        let frame = json!({
            "type": "ui.render",
            "version": 1,
            "viewId": "main",
            "rev": 1,
            "tree": case["tree"]
        });
        assert!(
            matches!(
                state.validate_and_apply(&frame.to_string()),
                FrameOutcome::Forward(_)
            ),
            "expected validTree '{}' to pass",
            case["name"]
        );
    }

    for case in fixtures["invalidTrees"].as_array().unwrap() {
        let mut state = ValidatedViewState::new("main".into());
        let mut tree = case["tree"].clone();
        if let Some(repeat) = case.get("repeatLabel") {
            let unit = repeat["unit"].as_str().unwrap();
            let count = usize::try_from(repeat["count"].as_u64().unwrap()).unwrap();
            tree["props"]["label"] = JsonValue::String(unit.repeat(count));
        }
        let frame = json!({
            "type": "ui.render",
            "version": 1,
            "viewId": "main",
            "rev": 1,
            "tree": tree
        });
        assert!(
            matches!(
                state.validate_and_apply(&frame.to_string()),
                FrameOutcome::Reject { .. }
            ),
            "expected invalidTree '{}' to be rejected",
            case["name"]
        );
    }
}

#[test]
fn event_validation_requires_matching_rev_node_and_bound_handler() {
    let mut state = ValidatedViewState::new("main".into());
    let initial = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "main",
        "rev": 1,
        "tree": {
            "type": "Stack",
            "children": [
                { "type": "Button", "key": "a/b", "props": { "label": "Save" }, "events": { "onPress": "h_1" } },
                { "type": "Button", "key": "0", "props": { "label": "Zero" }, "events": { "onPress": "h_2" } }
            ]
        }
    });
    assert!(matches!(
        state.validate_and_apply(&initial.to_string()),
        FrameOutcome::Forward(_)
    ));

    assert!(state.validate_event(1, "root/a%2Fb", "h_1"));
    assert!(state.validate_event(1, "root/%30", "h_2"));
    assert!(state.validate_event(0, "root/a%2Fb", "h_1"));
    assert!(!state.validate_event(0, "root/a%2Fb", "h_missing"));
    assert!(!state.validate_event(2, "root/a%2Fb", "h_1"));
    assert!(!state.validate_event(1, "root/missing", "h_1"));
    assert!(!state.validate_event(1, "root/a%2Fb", "h_2"));
    assert!(!state.validate_event(1, "root/0", "h_2"));

    let next = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "main",
        "rev": 2,
        "tree": {
            "type": "Stack",
            "children": [
                { "type": "Button", "key": "a/b", "props": { "label": "Save" }, "events": { "onPress": "h_1" } }
            ]
        }
    });
    assert!(matches!(
        state.validate_and_apply(&next.to_string()),
        FrameOutcome::Forward(_)
    ));
    assert!(!state.validate_event(2, "root/%30", "h_2"));
    assert!(!state.validate_event(2, "root/%30", "h_1"));
    assert!(state.validate_event(1, "root/%30", "h_1"));
    assert!(!state.validate_event(1, "root/%30", "h_2"));
}

#[test]
fn duplicate_handler_ids_are_rejected() {
    let mut state = ValidatedViewState::new("dup".into());
    let frame = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "dup",
        "rev": 1,
        "tree": {
            "type": "Stack",
            "children": [
                { "type": "Button", "key": "a", "props": { "label": "A" }, "events": { "onPress": "h_same" } },
                { "type": "Button", "key": "b", "props": { "label": "B" }, "events": { "onPress": "h_same" } }
            ]
        }
    });
    assert!(matches!(
        state.validate_and_apply(&frame.to_string()),
        FrameOutcome::Reject { .. }
    ));
    assert_eq!(state.current_rev(), 0);
}
