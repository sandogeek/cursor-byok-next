//! Compile-time TS erasure tests and `.byokplugin` archive / release-hash checks.

#[path = "../src/compile.rs"]
mod compile;

use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read as _, Write as _},
    path::Path,
};

use builtin_magpie::BUNDLED_PLUGINS;
use sha2::{Digest as _, Sha256};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn unpack_zip_hashes(archive_bytes: &[u8]) -> Result<(String, BTreeMap<String, String>), String> {
    let mut archive =
        ZipArchive::new(Cursor::new(archive_bytes)).map_err(|error| format!("bad zip: {error}"))?;
    let mut hashes = BTreeMap::new();
    let mut version = None;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| format!("bad zip entry: {error}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .name()
            .map_err(|error| format!("bad zip entry name: {error}"))?
            .into_owned();
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|error| format!("read zip entry {name}: {error}"))?;
        if name == "plugin.json" {
            let manifest: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|error| format!("invalid plugin.json in archive: {error}"))?;
            version = manifest
                .get("version")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
        }
        hashes.insert(name, sha256_hex(&bytes));
    }
    let version = version.ok_or_else(|| "archive missing plugin.json version".to_owned())?;
    Ok((version, hashes))
}

fn verify_archive_against_hashes_json(
    archive_bytes: &[u8],
    hashes_json: &str,
) -> Result<(), String> {
    let history: BTreeMap<String, BTreeMap<String, String>> =
        serde_json::from_str(hashes_json).map_err(|error| format!("bad hashes.json: {error}"))?;
    let (version, actual) = unpack_zip_hashes(archive_bytes)?;
    let expected = history
        .get(&version)
        .ok_or_else(|| format!("hashes.json has no entry for version '{version}'"))?;
    if expected != &actual {
        return Err(format!(
            "archive entries for version '{version}' do not match hashes.json:\nexpected: {expected:?}\nactual:   {actual:?}"
        ));
    }
    Ok(())
}

fn build_test_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (path, bytes) in files {
            writer
                .start_file(*path, opts)
                .expect("start test zip entry");
            writer.write_all(bytes).expect("write test zip entry");
        }
        writer.finish().expect("finish test zip");
    }
    cursor.into_inner()
}

#[test]
fn erases_types_preserving_modern_syntax_and_relative_imports() {
    let source = r"
import type { Thing } from './types.ts';
import { helper } from './helper.ts';
export { other } from './other.ts';
export * from './all.ts';
export enum Kind { First = 2, Second }
export class Counter { #value: number = 0; value(): number { return this.#value; } }
export const text: string = './literal.ts';
export const useHelper = helper;
export const module = await import('./dynamic.ts');
";
    let js = compile::compile(Path::new("probe.ts"), source).unwrap();
    assert!(js.contains("./helper.js"));
    assert!(js.contains("./other.js"));
    assert!(js.contains("./all.js"));
    assert!(js.contains("./dynamic.js"));
    assert!(
        js.contains("./literal.ts"),
        "ordinary string data must not be rewritten"
    );
    assert!(js.contains("#value"));
    assert!(!js.contains("import type"));
    assert!(!js.contains(": number"));
    assert!(!js.contains("require("));
    assert!(!js.contains("@oxc"));
}

#[test]
fn malformed_source_is_not_embedded() {
    assert!(compile::compile(Path::new("bad.ts"), "export const x: = ;").is_err());
}

#[test]
fn type_checks_are_separate_from_syntax_erasure() {
    // This is deliberately not a claim that oxc performs the full tsc type checker.
    assert!(
        compile::compile(
            Path::new("typed.ts"),
            "export const x: number = 'not a number';"
        )
        .is_ok()
    );
}

#[test]
fn bundled_archive_has_expected_layout_and_excludes_sources_and_dev_artifacts() {
    let bundled = &BUNDLED_PLUGINS[0];
    assert_eq!(bundled.id, "dev.cursorbyoknext.plugins.magpie");
    assert!(
        bundled.hashes_for(bundled.version).is_some(),
        "local build must inject current version hashes in memory"
    );

    let mut archive = ZipArchive::new(Cursor::new(bundled.archive)).unwrap();
    let mut paths = Vec::new();
    let mut ui_bundle = String::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        assert!(!entry.is_dir(), "unexpected directory entry: {name}");
        if name == "ui/bundle.js" {
            entry.read_to_string(&mut ui_bundle).unwrap();
        }
        paths.push(name);
    }

    assert_eq!(
        paths,
        vec![
            "assets/magpie.svg",
            "magpie/catalog.js",
            "magpie/main.js",
            "magpie/provider.js",
            "magpie/resources.js",
            "plugin.json",
            "ui/bundle.js",
        ]
    );
    assert!(!ui_bundle.contains("jsxDEV"));
    assert!(!ui_bundle.contains("from \"nsh\""));
    assert!(ui_bundle.contains("__byokViewHost"));
}

#[test]
fn release_hash_verification_rejects_modified_added_or_removed_entries() {
    let manifest = br#"{"version":"0.2.0"}"#;
    let main_js = b"export default {};";
    let ui_js = b"mount(() => null);";
    let base = build_test_zip(&[
        ("magpie/main.js", main_js),
        ("plugin.json", manifest),
        ("ui/bundle.js", ui_js),
    ]);
    let hashes_json = serde_json::json!({
        "0.2.0": {
            "magpie/main.js": sha256_hex(main_js),
            "plugin.json": sha256_hex(manifest),
            "ui/bundle.js": sha256_hex(ui_js),
        }
    })
    .to_string();

    assert!(verify_archive_against_hashes_json(&base, &hashes_json).is_ok());

    let modified = build_test_zip(&[
        ("magpie/main.js", b"export default { tampered: true };"),
        ("plugin.json", manifest),
        ("ui/bundle.js", ui_js),
    ]);
    assert!(verify_archive_against_hashes_json(&modified, &hashes_json).is_err());

    let added = build_test_zip(&[
        ("extra.js", b"export const extra = 1;"),
        ("magpie/main.js", main_js),
        ("plugin.json", manifest),
        ("ui/bundle.js", ui_js),
    ]);
    assert!(verify_archive_against_hashes_json(&added, &hashes_json).is_err());

    let removed = build_test_zip(&[("plugin.json", manifest), ("ui/bundle.js", ui_js)]);
    assert!(verify_archive_against_hashes_json(&removed, &hashes_json).is_err());

    let unrecorded = build_test_zip(&[
        ("magpie/main.js", main_js),
        ("plugin.json", br#"{"version":"0.3.0"}"#),
        ("ui/bundle.js", ui_js),
    ]);
    assert!(verify_archive_against_hashes_json(&unrecorded, &hashes_json).is_err());
}

#[test]
#[ignore = "invoked by release verification to check embedded archive against committed hashes.json"]
fn verify_bundled_archive_against_committed_hashes() {
    let archive_bytes = match std::env::var("BUILTIN_MAGPIE_VERIFY_ARCHIVE") {
        Ok(path) => fs::read(&path).expect("read BUILTIN_MAGPIE_VERIFY_ARCHIVE"),
        Err(_) => BUNDLED_PLUGINS[0].archive.to_vec(),
    };
    let hashes_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("hashes.json");
    let hashes_json =
        fs::read_to_string(hashes_path).expect("read crates/builtin-magpie/hashes.json");
    verify_archive_against_hashes_json(&archive_bytes, &hashes_json)
        .expect("bundled archive must match committed hashes.json");
}

#[test]
#[ignore = "invoked by `.github/scripts/builtin-magpie.mjs record` to extract unpacked archive hashes"]
fn dump_current_archive_hashes() {
    let out_path = std::env::var("BUILTIN_MAGPIE_DUMP_HASHES")
        .expect("BUILTIN_MAGPIE_DUMP_HASHES must be set");
    let (version, hashes) =
        unpack_zip_hashes(BUNDLED_PLUGINS[0].archive).expect("unpack BUNDLED_PLUGINS[0].archive");
    let payload = serde_json::json!({
        "version": version,
        "hashes": hashes,
    });
    fs::write(out_path, serde_json::to_string_pretty(&payload).unwrap()).unwrap();
}
