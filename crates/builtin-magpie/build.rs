//! Validates the UI release build receipt, compiles Magpie backend TypeScript
//! via `oxc`, packs `magpie.byokplugin` into `OUT_DIR`, and generates
//! `bundled_plugins.rs`. Never mutates the source tree.

#[path = "src/compile.rs"]
mod compile;

use std::{
    collections::BTreeMap,
    env,
    error::Error,
    fmt::Write as _,
    fs,
    io::{Cursor, Write as _},
    path::{Path, PathBuf},
};

use serde_json::Value;
use sha2::{Digest as _, Sha256};
use zip::{CompressionMethod, DateTime, ZipWriter, write::SimpleFileOptions};

const REBUILD_HINT: &str =
    "run `node .github/scripts/builtin-magpie.mjs build` from the repository root";

fn main() -> Result<(), Box<dyn Error>> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let out_dir = PathBuf::from(env::var("OUT_DIR")?);

    let desktop_cargo = manifest_dir.join("../../apps/desktop/Cargo.toml");
    println!("cargo:rerun-if-changed={}", desktop_cargo.display());
    println!("cargo:rerun-if-env-changed=BUILTIN_MAGPIE_VERIFY_RELEASE");
    let expected_nsh = read_expected_nsh_version(&desktop_cargo)?;

    let plugin_json_path = manifest_dir.join("plugin.json");
    let hashes_json_path = manifest_dir.join("hashes.json");
    println!("cargo:rerun-if-changed={}", plugin_json_path.display());
    println!("cargo:rerun-if-changed={}", hashes_json_path.display());

    let plugin_bytes = fs::read(&plugin_json_path)?;
    let manifest: Value = serde_json::from_slice(&plugin_bytes)?;
    let id = required_string(&manifest, "/id", "plugin.json id")?;
    let version = required_string(&manifest, "/version", "plugin.json version")?;
    let entry = required_string(&manifest, "/entry", "plugin.json entry")?;
    let ui_entry = required_string(&manifest, "/ui/entry", "plugin.json ui.entry")?;
    let icon = required_string(&manifest, "/icon", "plugin.json icon")?;

    let ui_dir = manifest_dir.join("ui");
    let ui_nsh_bytes = fs::read(ui_dir.join("nsh.json"))?;
    let ui_nsh: Value = serde_json::from_slice(&ui_nsh_bytes)?;
    let ui_version = required_string(&ui_nsh, "/version", "ui/nsh.json version")?;
    if ui_version != version {
        return Err(format!(
            "plugin.json version ({version}) does not match ui/nsh.json version ({ui_version})"
        )
        .into());
    }

    let bundle_bytes = validate_ui_build(&ui_dir, &expected_nsh)?;

    let mut package_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    package_files.insert("plugin.json".into(), plugin_bytes);
    package_files.insert(ui_entry.to_owned(), bundle_bytes);

    collect_static_tree(&manifest_dir.join("assets"), "assets", &mut package_files)?;
    let ui_assets_dir = ui_dir.join("assets");
    if ui_assets_dir.exists() {
        collect_static_tree(&ui_assets_dir, "ui/assets", &mut package_files)?;
    }
    collect_backend_modules(&manifest_dir.join("magpie"), &mut package_files)?;

    for (label, required_path) in [("entry", entry), ("ui.entry", ui_entry), ("icon", icon)] {
        if !package_files.contains_key(required_path) {
            return Err(format!(
                "builtin-magpie plugin.json {label} '{required_path}' missing from built package"
            )
            .into());
        }
    }

    let archive_path = out_dir.join("magpie.byokplugin");
    write_deterministic_zip(&archive_path, &package_files)?;

    let current_hashes: BTreeMap<String, String> = package_files
        .iter()
        .map(|(rel, bytes)| (rel.clone(), sha256_hex(bytes)))
        .collect();

    let committed_history: BTreeMap<String, BTreeMap<String, String>> =
        serde_json::from_slice(&fs::read(&hashes_json_path)?)?;

    if env::var("BUILTIN_MAGPIE_VERIFY_RELEASE").as_deref() == Ok("1") {
        verify_release_hashes(&committed_history, version, &current_hashes)?;
    }

    let mut history = committed_history;
    history.insert(version.to_owned(), current_hashes);

    let archive_str = archive_path.to_string_lossy();
    let mut generated = String::new();
    writeln!(
        generated,
        "/// All bundled plugins embedded into the desktop host."
    )?;
    writeln!(
        generated,
        "pub const BUNDLED_PLUGINS: &[BundledPlugin] = &["
    )?;
    writeln!(generated, "    BundledPlugin {{")?;
    writeln!(generated, "        id: {id:?},")?;
    writeln!(generated, "        version: {version:?},")?;
    writeln!(
        generated,
        "        archive: include_bytes!({archive_str:?}),"
    )?;
    writeln!(generated, "        history: &[")?;
    for (history_version, hashes) in &history {
        writeln!(generated, "            BundledPluginVersion {{")?;
        writeln!(generated, "                version: {history_version:?},")?;
        writeln!(generated, "                file_hashes: &[")?;
        for (rel, digest) in hashes {
            writeln!(generated, "                    ({rel:?}, {digest:?}),")?;
        }
        writeln!(generated, "                ],")?;
        writeln!(generated, "            }},")?;
    }
    writeln!(generated, "        ],")?;
    writeln!(generated, "    }},")?;
    writeln!(generated, "];")?;
    fs::write(out_dir.join("bundled_plugins.rs"), generated)?;
    Ok(())
}

fn required_string<'a>(
    value: &'a Value,
    pointer: &str,
    label: &str,
) -> Result<&'a str, Box<dyn Error>> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| format!("builtin-magpie missing non-empty string {label}").into())
}

fn read_expected_nsh_version(desktop_cargo: &Path) -> Result<String, Box<dyn Error>> {
    let text = fs::read_to_string(desktop_cargo)?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("nsh-core")
            && let Some((_, quoted)) = rest.split_once('"')
            && let Some((raw_ver, _)) = quoted.split_once('"')
        {
            let version = raw_ver.trim().trim_start_matches('=');
            if !version.is_empty() {
                return Ok(version.to_owned());
            }
        }
    }
    Err(format!(
        "could not read nsh-core version from {}",
        desktop_cargo.display()
    )
    .into())
}

fn validate_ui_build(ui_dir: &Path, expected_nsh: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    let receipt_path = ui_dir.join(".nsh/build-receipt.json");
    let bundle_path = ui_dir.join(".nsh/out/bundle.js");
    println!("cargo:rerun-if-changed={}", receipt_path.display());
    println!("cargo:rerun-if-changed={}", bundle_path.display());

    let mut actual_inputs = BTreeMap::new();
    collect_ui_inputs(ui_dir, ui_dir, &mut actual_inputs)?;

    let receipt_bytes = fs::read(&receipt_path).map_err(|error| {
        format!(
            "missing or unreadable UI build receipt ({}): {error}; {REBUILD_HINT}",
            receipt_path.display()
        )
    })?;
    let receipt: Value = serde_json::from_slice(&receipt_bytes).map_err(|error| {
        format!(
            "invalid UI build receipt ({}): {error}; {REBUILD_HINT}",
            receipt_path.display()
        )
    })?;

    if receipt.get("schema").and_then(Value::as_u64) != Some(1) {
        return Err(format!("unsupported UI build receipt schema; {REBUILD_HINT}").into());
    }
    if receipt.get("release").and_then(Value::as_bool) != Some(true) {
        return Err(format!("UI build receipt is not release mode; {REBUILD_HINT}").into());
    }
    let receipt_nsh = receipt
        .get("nshVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    if receipt_nsh != expected_nsh {
        return Err(format!(
            "UI build receipt nshVersion '{receipt_nsh}' != expected '{expected_nsh}'; {REBUILD_HINT}"
        )
        .into());
    }
    if receipt.get("bundlePath").and_then(Value::as_str) != Some(".nsh/out/bundle.js") {
        return Err(format!("UI build receipt has unexpected bundlePath; {REBUILD_HINT}").into());
    }
    let expected_inputs: BTreeMap<String, String> = receipt
        .get("inputs")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("UI build receipt missing inputs map; {REBUILD_HINT}"))?
        .iter()
        .map(|(key, value)| {
            let digest = value.as_str().ok_or_else(|| {
                format!("UI build receipt input '{key}' is not a string; {REBUILD_HINT}")
            })?;
            Ok((key.clone(), digest.to_owned()))
        })
        .collect::<Result<BTreeMap<_, _>, String>>()?;

    if expected_inputs != actual_inputs {
        return Err(format!(
            "UI inputs changed since the last build (receipt inputs no longer match files under crates/builtin-magpie/ui); {REBUILD_HINT}"
        )
        .into());
    }

    let bundle_bytes = fs::read(&bundle_path).map_err(|error| {
        format!(
            "missing UI release bundle ({}): {error}; {REBUILD_HINT}",
            bundle_path.display()
        )
    })?;
    let bundle_text = std::str::from_utf8(&bundle_bytes).map_err(|error| {
        format!(
            "UI bundle is not valid UTF-8 ({}): {error}; {REBUILD_HINT}",
            bundle_path.display()
        )
    })?;
    let expected_bundle_sha = receipt
        .get("bundleSha256")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("UI build receipt missing bundleSha256; {REBUILD_HINT}"))?;
    let actual_bundle_sha = sha256_hex(&bundle_bytes);
    if actual_bundle_sha != expected_bundle_sha {
        return Err(format!(
            "UI bundle SHA-256 '{actual_bundle_sha}' does not match receipt '{expected_bundle_sha}'; {REBUILD_HINT}"
        )
        .into());
    }
    if !bundle_text.contains("\"development\":false")
        || bundle_text.contains("\"development\":true")
    {
        return Err(format!(
            "UI bundle is not a release build (expected development:false); {REBUILD_HINT}"
        )
        .into());
    }
    Ok(bundle_bytes)
}

fn collect_ui_inputs(
    root: &Path,
    current: &Path,
    out: &mut BTreeMap<String, String>,
) -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed={}", current.display());
    let mut entries = fs::read_dir(current)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        if name == ".nsh" || name == ".DS_Store" {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_dir() {
            collect_ui_inputs(root, &path, out)?;
        } else if meta.file_type().is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
            let rel = relative_unix_path(root, &path)?;
            out.insert(rel, sha256_hex(&fs::read(&path)?));
        }
    }
    Ok(())
}

fn collect_static_tree(
    dir: &Path,
    prefix: &str,
    out: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), Box<dyn Error>> {
    let mut files = Vec::new();
    walk_dir(dir, &mut files)?;
    files.sort();
    for path in files {
        if path.file_name().is_some_and(|name| name == ".DS_Store") {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        let rel = format!("{prefix}/{}", relative_unix_path(dir, &path)?);
        out.insert(rel, fs::read(&path)?);
    }
    Ok(())
}

fn collect_backend_modules(
    dir: &Path,
    out: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), Box<dyn Error>> {
    let mut files = Vec::new();
    walk_dir(dir, &mut files)?;
    files.sort();
    for path in files {
        println!("cargo:rerun-if-changed={}", path.display());
        let rel = relative_unix_path(dir, &path)?;
        if rel.to_ascii_lowercase().ends_with(".d.ts")
            || !Path::new(&rel)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ts"))
        {
            continue;
        }
        let compiled = compile::compile(&path, &fs::read_to_string(&path)?)?;
        let js_rel = Path::new(&rel)
            .with_extension("js")
            .to_string_lossy()
            .replace('\\', "/");
        out.insert(format!("magpie/{js_rel}"), compiled.into_bytes());
    }
    Ok(())
}

fn walk_dir(root: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    println!("cargo:rerun-if-changed={}", root.display());
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.is_dir() {
            walk_dir(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

fn relative_unix_path(root: &Path, path: &Path) -> Result<String, Box<dyn Error>> {
    Ok(path
        .strip_prefix(root)?
        .to_string_lossy()
        .replace('\\', "/"))
}

fn write_deterministic_zip(
    archive_path: &Path,
    package_files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), Box<dyn Error>> {
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::default());
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buffer);
        for (rel, bytes) in package_files {
            writer.start_file(rel, options)?;
            writer.write_all(bytes)?;
        }
        writer.finish()?;
    }
    fs::write(archive_path, buffer.into_inner())?;
    Ok(())
}

fn verify_release_hashes(
    committed: &BTreeMap<String, BTreeMap<String, String>>,
    version: &str,
    actual: &BTreeMap<String, String>,
) -> Result<(), Box<dyn Error>> {
    let expected = committed.get(version).ok_or_else(|| {
        format!(
            "hashes.json has no entry for release version '{version}'; run `node .github/scripts/builtin-magpie.mjs record` and commit hashes.json"
        )
    })?;
    if expected != actual {
        return Err(format!(
            "built Magpie package for version '{version}' does not match committed crates/builtin-magpie/hashes.json"
        )
        .into());
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
