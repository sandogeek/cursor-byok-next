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
    let save_node = &state.tree_json().unwrap()["children"][0];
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
    let save_node = &state.tree_json().unwrap()["children"][0];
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

    // Text node > 16 KB (UTF-8 bytes)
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
        FrameOutcome::Resync {
            expected_rev: 0,
            ..
        }
    ));

    // Total frame > 256 KB across valid-sized text nodes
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
        FrameOutcome::Resync {
            expected_rev: 0,
            ..
        }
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
                FrameOutcome::Resync { .. }
            ),
            "expected invalidTree '{}' to be rejected",
            case["name"]
        );
    }
}

#[test]
fn shared_fixtures_enforce_patch_consistency_and_rejections() {
    let raw =
        include_str!("../../../../../../packages/plugin-ui/test/fixtures/protocol-cases.json");
    let fixtures: JsonValue = serde_json::from_str(raw).expect("shared fixtures parse");

    for case in fixtures["patchConsistencyCases"].as_array().unwrap() {
        let mut state = ValidatedViewState::new("main".into());
        let render = json!({
            "type": "ui.render",
            "version": 1,
            "viewId": "main",
            "rev": 1,
            "tree": case["initial"]
        });
        assert!(matches!(
            state.validate_and_apply(&render.to_string()),
            FrameOutcome::Forward(_)
        ));
        let patch = json!({
            "type": "ui.patch",
            "version": 1,
            "viewId": "main",
            "baseRev": 1,
            "rev": 2,
            "ops": case["ops"]
        });
        assert!(
            matches!(
                state.validate_and_apply(&patch.to_string()),
                FrameOutcome::Forward(_)
            ),
            "expected patchConsistencyCase '{}' to succeed",
            case["name"]
        );
        assert_eq!(
            state.tree_json().unwrap(),
            case["expected"],
            "tree mismatch for '{}'",
            case["name"]
        );
        assert_exact_byte_accounting(&state);
    }

    for case in fixtures["invalidPatches"].as_array().unwrap() {
        let mut state = ValidatedViewState::new("main".into());
        let render = json!({
            "type": "ui.render",
            "version": 1,
            "viewId": "main",
            "rev": 1,
            "tree": case["initial"]
        });
        assert!(matches!(
            state.validate_and_apply(&render.to_string()),
            FrameOutcome::Forward(_)
        ));
        let patch = json!({
            "type": "ui.patch",
            "version": 1,
            "viewId": "main",
            "baseRev": 1,
            "rev": 2,
            "ops": case["ops"]
        });
        assert!(
            matches!(
                state.validate_and_apply(&patch.to_string()),
                FrameOutcome::Resync { .. }
            ),
            "expected invalidPatch '{}' to be rejected",
            case["name"]
        );
        assert_eq!(state.tree_json().unwrap(), case["initial"]);
        assert_exact_byte_accounting(&state);
    }
}

#[test]
fn event_validation_requires_matching_rev_node_and_bound_handler_and_bounds_frontend_resync() {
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
    // A host rev that trails the VM is authorized by the handler binding alone.
    assert!(state.validate_event(0, "root/a%2Fb", "h_1"));
    assert!(!state.validate_event(0, "root/a%2Fb", "h_missing"));
    // A rev from the future is refused: the host cannot know a not-yet-sent tree.
    assert!(!state.validate_event(2, "root/a%2Fb", "h_1"));
    assert!(!state.validate_event(1, "root/missing", "h_1"));
    assert!(!state.validate_event(1, "root/a%2Fb", "h_2"));
    assert!(!state.validate_event(1, "root/0", "h_2"));

    // First frontend resync is non-fatal, second consecutive without successful patch is fatal
    assert!(matches!(
        state.request_frontend_resync(),
        FrameOutcome::Resync {
            expected_rev: 1,
            fatal: false,
            ..
        }
    ));
    assert!(matches!(
        state.request_frontend_resync(),
        FrameOutcome::Resync {
            expected_rev: 1,
            fatal: true,
            ..
        }
    ));

    // Successful patch resets frontend resync streak
    let patch = json!({
        "type": "ui.patch",
        "version": 1,
        "viewId": "main",
        "baseRev": 1,
        "rev": 2,
        "ops": [{ "op": "remove", "path": "root/%30" }]
    });
    assert!(matches!(
        state.validate_and_apply(&patch.to_string()),
        FrameOutcome::Forward(_)
    ));
    assert!(!state.validate_event(2, "root/%30", "h_2"));
    // In sync, a path that no longer resolves stays rejected even when the handler lives elsewhere.
    assert!(!state.validate_event(2, "root/%30", "h_1"));
    // Trailing rev with a still-bound handler is accepted.
    assert!(state.validate_event(1, "root/%30", "h_1"));
    assert!(!state.validate_event(1, "root/%30", "h_2"));
    assert!(matches!(
        state.request_frontend_resync(),
        FrameOutcome::Resync {
            expected_rev: 2,
            fatal: false,
            ..
        }
    ));
}

fn assert_exact_byte_accounting(state: &ValidatedViewState) {
    let shadow = state.tree.as_ref().expect("tree present");
    let serialized_len = serde_json::to_vec(&shadow.to_json_value())
        .expect("tree serializable")
        .len();
    assert_eq!(
        shadow.total_bytes(),
        serialized_len,
        "incremental byte accounting drifted from serde_json::to_vec"
    );
}

#[test]
fn rollback_restores_exact_state_on_mid_batch_failure() {
    let mut state = ValidatedViewState::new("rb".into());
    let initial = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "rb",
        "rev": 1,
        "tree": {
            "type": "Stack",
            "key": "root",
            "children": [
                { "type": "Button", "key": "b1", "props": { "label": "One" }, "events": { "onPress": "h_1" } },
                { "type": "Text", "key": "t1", "children": ["hello"] },
                { "type": "Badge", "key": "leaf", "props": { "label": "tag" } }
            ]
        }
    });
    assert!(
        matches!(
            state.validate_and_apply(&initial.to_string()),
            FrameOutcome::Forward(_)
        ),
        "initial render must succeed"
    );
    let baseline = state.tree_json().unwrap();
    assert_exact_byte_accounting(&state);

    // Op 0..5 mutate props, events, text, remove, move, and initialize children on leaf,
    // then op 6 duplicates handler id `h_1` -> entire batch must roll back cleanly.
    let failing_batch = json!({
        "type": "ui.patch",
        "version": 1,
        "viewId": "rb",
        "baseRev": 1,
        "rev": 2,
        "ops": [
            { "op": "update", "path": "root/b1", "props": { "label": "Changed" }, "events": { "onPress": "h_1_new" } },
            { "op": "text", "path": "root/t1/0", "value": "world" },
            { "op": "insert", "parentPath": "root/leaf", "index": 0, "node": { "type": "Text", "key": "inner", "children": ["x"] } },
            { "op": "move", "path": "root/t1", "toParentPath": "root", "toIndex": 0 },
            { "op": "remove", "path": "root/b1" },
            {
                "op": "insert",
                "parentPath": "root",
                "index": 0,
                "node": { "type": "Button", "key": "b2", "props": { "label": "Two" }, "events": { "onPress": "h_dup" } }
            },
            {
                "op": "insert",
                "parentPath": "root",
                "index": 1,
                "node": { "type": "Button", "key": "b3", "props": { "label": "Three" }, "events": { "onPress": "h_dup" } }
            }
        ]
    });
    assert!(
        matches!(
            state.validate_and_apply(&failing_batch.to_string()),
            FrameOutcome::Resync {
                expected_rev: 1,
                ..
            }
        ),
        "batch with duplicate handler must resync"
    );
    assert_eq!(state.current_rev(), 1);
    assert_eq!(state.tree_json().unwrap(), baseline);
    assert_exact_byte_accounting(&state);
    assert!(
        state.validate_event(1, "root/b1", "h_1"),
        "original event binding must still validate after rollback"
    );
}

#[test]
fn handler_id_can_be_reassigned_within_same_patch_batch() {
    let mut state = ValidatedViewState::new("swap".into());
    let initial = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "swap",
        "rev": 1,
        "tree": {
            "type": "Stack",
            "children": [
                { "type": "Button", "key": "b1", "props": { "label": "1" }, "events": { "onPress": "h_shared" } },
                { "type": "Button", "key": "b2", "props": { "label": "2" } }
            ]
        }
    });
    assert!(
        matches!(
            state.validate_and_apply(&initial.to_string()),
            FrameOutcome::Forward(_)
        ),
        "initial render must succeed"
    );

    let reassign_patch = json!({
        "type": "ui.patch",
        "version": 1,
        "viewId": "swap",
        "baseRev": 1,
        "rev": 2,
        "ops": [
            { "op": "update", "path": "root/b1", "events": {} },
            { "op": "update", "path": "root/b2", "events": { "onPress": "h_shared" } }
        ]
    });
    assert!(
        matches!(
            state.validate_and_apply(&reassign_patch.to_string()),
            FrameOutcome::Forward(_)
        ),
        "handler id freed and reused in same batch must succeed"
    );
    assert!(
        !state.validate_event(2, "root/b1", "h_shared"),
        "old node handler cleared"
    );
    assert!(
        state.validate_event(2, "root/b2", "h_shared"),
        "new node handler active"
    );
    assert_exact_byte_accounting(&state);
}

#[test]
fn benchmark_max_scale_2000_nodes_and_500_ops() {
    let mut state = ValidatedViewState::new("bench".into());
    let children: Vec<_> = (0..1999)
        .map(|i| json!({ "type": "Text", "key": format!("k{i}"), "props": { "variant": "body" } }))
        .collect();
    let render = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "bench",
        "rev": 1,
        "tree": { "type": "Stack", "children": children }
    })
    .to_string();
    let render_started = std::time::Instant::now();
    assert!(
        matches!(state.validate_and_apply(&render), FrameOutcome::Forward(_)),
        "initial 2000-node render must succeed"
    );
    let render_elapsed = render_started.elapsed();
    assert_exact_byte_accounting(&state);

    // Head 500 ops (k0..k499)
    let head_ops: Vec<_> = (0..500)
        .map(|i| json!({ "op": "update", "path": format!("root/k{i}"), "props": { "tone": "success" } }))
        .collect();
    let head_patch = json!({
        "type": "ui.patch",
        "version": 1,
        "viewId": "bench",
        "baseRev": 1,
        "rev": 2,
        "ops": head_ops
    })
    .to_string();
    let head_started = std::time::Instant::now();
    assert!(
        matches!(
            state.validate_and_apply(&head_patch),
            FrameOutcome::Forward(_)
        ),
        "head 500-op patch must succeed"
    );
    let head_elapsed = head_started.elapsed();

    // Worst-case tail 500 ops (k1499..k1998) — previously required 2000 × 500 linear scans
    let tail_ops: Vec<_> = (1499..1999)
        .map(|i| json!({ "op": "update", "path": format!("root/k{i}"), "props": { "tone": "warning" } }))
        .collect();
    let tail_patch = json!({
        "type": "ui.patch",
        "version": 1,
        "viewId": "bench",
        "baseRev": 2,
        "rev": 3,
        "ops": tail_ops
    })
    .to_string();
    let tail_started = std::time::Instant::now();
    assert!(
        matches!(
            state.validate_and_apply(&tail_patch),
            FrameOutcome::Forward(_)
        ),
        "tail 500-op patch must succeed"
    );
    let tail_elapsed = tail_started.elapsed();
    assert_exact_byte_accounting(&state);

    eprintln!(
        "rust validate_and_apply 2000 nodes: render={render_elapsed:?}, head_500_ops={head_elapsed:?}, tail_500_ops={tail_elapsed:?}"
    );
    assert!(
        head_elapsed.as_millis() < 150,
        "head 500 ops unexpectedly slow: {head_elapsed:?}"
    );
    assert!(
        tail_elapsed.as_millis() < 150,
        "tail 500 ops unexpectedly slow: {tail_elapsed:?}"
    );
}

fn build_multi_round_patches(rounds: u64) -> Vec<String> {
    let mut patches = Vec::with_capacity(usize::try_from(rounds).unwrap());
    for round in 0..rounds {
        let base_rev = 1 + round;
        let next_rev = base_rev + 1;
        let mut ops = Vec::with_capacity(MAX_PATCH_OPS);
        for i in 0..400 {
            let idx = 1599 + i;
            ops.push(json!({
                "op": "update",
                "path": format!("root/k{idx}"),
                "props": { "label": format!("Item {idx} r{round}"), "disabled": round % 2 == 0 }
            }));
        }
        for i in 0..25 {
            let key = format!("churn_{}", i + (round * 25));
            let old_idx = 1000 + i;
            let remove_key = if round == 0 {
                format!("k{old_idx}")
            } else {
                format!("churn_{}", i + ((round - 1) * 25))
            };
            ops.push(json!({ "op": "remove", "path": format!("root/{remove_key}") }));
            ops.push(json!({
                "op": "insert",
                "parentPath": "root",
                "index": 1000 + i,
                "node": {
                    "type": "Button",
                    "key": key,
                    "props": { "label": format!("New {round}_{i}"), "variant": "ghost" },
                    "events": { "onPress": format!("hc_{round}_{i}") }
                }
            }));
        }
        for i in 0..50 {
            let idx = 1500 + i;
            ops.push(json!({
                "op": "move",
                "path": format!("root/k{idx}"),
                "toParentPath": "root",
                "toIndex": 1549 - i
            }));
        }
        assert_eq!(ops.len(), MAX_PATCH_OPS);
        patches.push(
            json!({
                "type": "ui.patch",
                "version": 1,
                "viewId": "bench-multi",
                "baseRev": base_rev,
                "rev": next_rev,
                "ops": ops
            })
            .to_string(),
        );
    }
    patches
}

#[test]
fn benchmark_multi_round_2000_nodes_500_ops() {
    const ROUNDS: u64 = 20;
    let mut state = ValidatedViewState::new("bench-multi".into());
    let children: Vec<_> = (0..1999)
        .map(|i| {
            json!({
                "type": "Button",
                "key": format!("k{i}"),
                "props": { "label": format!("Item {i}"), "variant": "secondary" },
                "events": { "onPress": format!("h_{i}") }
            })
        })
        .collect();
    let render = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "bench-multi",
        "rev": 1,
        "tree": { "type": "Stack", "children": children }
    })
    .to_string();
    assert!(
        matches!(state.validate_and_apply(&render), FrameOutcome::Forward(_)),
        "multi-round initial render must succeed"
    );

    let patches = build_multi_round_patches(ROUNDS);
    let mut per_round = Vec::with_capacity(patches.len());
    let total_started = std::time::Instant::now();
    for patch in &patches {
        let t0 = std::time::Instant::now();
        assert!(
            matches!(state.validate_and_apply(patch), FrameOutcome::Forward(_)),
            "multi-round patch must succeed"
        );
        per_round.push(t0.elapsed());
    }
    let total_elapsed = total_started.elapsed();
    assert_exact_byte_accounting(&state);
    assert_eq!(state.tree.as_ref().unwrap().total_nodes, MAX_TREE_NODES);

    per_round.sort_unstable();
    let mean = total_elapsed / u32::try_from(ROUNDS).unwrap();
    let p95 = per_round[(per_round.len() * 95) / 100];
    let max = *per_round.last().unwrap();
    eprintln!(
        "rust multi-round (2000 nodes × 500 ops × {ROUNDS} rounds = {} ops): total={total_elapsed:?}, mean={mean:?}, p95={p95:?}, max={max:?}",
        ROUNDS * 500
    );
    assert!(
        total_elapsed.as_millis() < 1500,
        "multi-round unexpectedly slow: {total_elapsed:?}"
    );
}

fn build_deep_near_limit_fixture() -> (String, String) {
    use std::fmt::Write as _;

    let mut leaves = Vec::with_capacity(992);
    for i in 0..992 {
        leaves.push(json!({
            "type": "ListItem",
            "key": format!("item_{i}"),
            "props": {
                "title": format!("Row #{i} payload"),
                "subtitle": "benchmark-subtitle-padding-for-realistic-size",
                "accessory": "v1"
            },
            "events": { "onPress": format!("press_{i}") },
            "children": [format!("text_{i}")]
        }));
    }
    let mut nested = json!({
        "type": "List",
        "key": "list",
        "props": { "emptyText": "empty" },
        "children": leaves
    });
    let mut prefix = String::from("root");
    for lvl in (1..15).rev() {
        nested = json!({
            "type": "Stack",
            "key": format!("lvl_{lvl}"),
            "props": { "direction": "column", "gap": "sm" },
            "children": [nested]
        });
    }
    nested = json!({
        "type": "Stack",
        "key": "root",
        "props": { "direction": "column", "gap": "sm" },
        "children": [nested]
    });
    for lvl in 1..15 {
        let _ = write!(prefix, "/lvl_{lvl}");
    }
    prefix.push_str("/list");
    let render = json!({
        "type": "ui.render",
        "version": 1,
        "viewId": "bench-deep",
        "rev": 1,
        "tree": nested
    })
    .to_string();
    (render, prefix)
}

#[test]
fn benchmark_near_limit_payload_deep_tree_and_full_rollback() {
    let mut state = ValidatedViewState::new("bench-deep".into());
    let (render, prefix) = build_deep_near_limit_fixture();
    assert!(
        matches!(state.validate_and_apply(&render), FrameOutcome::Forward(_)),
        "deep 2000-node render must succeed"
    );
    assert_eq!(state.tree.as_ref().unwrap().total_nodes, MAX_TREE_NODES);
    let initial_bytes = state.tree.as_ref().unwrap().total_bytes();
    assert!(
        initial_bytes > 150_000 && initial_bytes <= MAX_TREE_BYTES,
        "unexpected initial payload size: {initial_bytes}"
    );

    let mut rounds_elapsed = Vec::with_capacity(10);
    for r in 0..10_u64 {
        let ops: Vec<_> = (0..250)
            .flat_map(|i| {
                let idx = 742 + i;
                [
                    json!({
                        "op": "update",
                        "path": format!("{prefix}/item_{idx}"),
                        "props": { "title": format!("Row #{idx} r{r}"), "accessory": "v2" }
                    }),
                    json!({
                        "op": "text",
                        "path": format!("{prefix}/item_{idx}/0"),
                        "value": format!("updated_text_{idx}_r{r}")
                    }),
                ]
            })
            .collect();
        let patch = json!({
            "type": "ui.patch",
            "version": 1,
            "viewId": "bench-deep",
            "baseRev": 1 + r,
            "rev": 2 + r,
            "ops": ops
        })
        .to_string();
        let t0 = std::time::Instant::now();
        assert!(
            matches!(state.validate_and_apply(&patch), FrameOutcome::Forward(_)),
            "deep tree patch round {r} must succeed"
        );
        rounds_elapsed.push(t0.elapsed());
    }
    assert_exact_byte_accounting(&state);

    let mut rollback_ops: Vec<_> = (490..989)
        .map(|i| {
            json!({
                "op": "update",
                "path": format!("{prefix}/item_{i}"),
                "props": { "title": "rolled-back", "disabled": true }
            })
        })
        .collect();
    rollback_ops.push(json!({
        "op": "update",
        "path": format!("{prefix}/item_991"),
        "events": { "onPress": "press_0" }
    }));
    let rollback_patch = json!({
        "type": "ui.patch",
        "version": 1,
        "viewId": "bench-deep",
        "baseRev": 11,
        "rev": 12,
        "ops": rollback_ops
    })
    .to_string();
    let rb_started = std::time::Instant::now();
    assert!(
        matches!(
            state.validate_and_apply(&rollback_patch),
            FrameOutcome::Resync {
                expected_rev: 11,
                ..
            }
        ),
        "duplicate handler on 500th op must roll back"
    );
    let rb_elapsed = rb_started.elapsed();
    assert_exact_byte_accounting(&state);

    let sum: std::time::Duration = rounds_elapsed.iter().copied().sum();
    let mean = sum / u32::try_from(rounds_elapsed.len()).unwrap();
    eprintln!(
        "rust deep+near-limit ({initial_bytes} B, depth 18, 2000 nodes): 10×500 ops total={sum:?}, mean={mean:?}, 500th-op-rollback={rb_elapsed:?}"
    );
    assert!(
        sum.as_millis() < 1000,
        "deep tree multi-round unexpectedly slow: {sum:?}"
    );
    assert!(
        rb_elapsed.as_millis() < 150,
        "rollback unexpectedly slow: {rb_elapsed:?}"
    );
}
