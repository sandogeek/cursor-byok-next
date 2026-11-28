//! Verifies the workspace lockfile pins exactly one `quickjs-jit-sys` version.

#[test]
fn lockfile_has_one_pinned_quickjs_sys() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let lock = std::fs::read_to_string(root).unwrap();
    let marker = "name = \"quickjs-jit-sys\"";
    assert_eq!(lock.matches(marker).count(), 1);
    assert!(
        lock.split_once(marker)
            .unwrap()
            .1
            .starts_with("\nversion = \"0.14.2\"")
    );
}
