//! Build-time TypeScript erasure for the embedded plugin module table.
use oxc::{
    allocator::Allocator,
    ast::ast::{
        ExportAllDeclaration, ExportFromDeclaration, Expression, ImportDeclaration,
        ImportExpression, StringLiteral,
    },
    ast_visit::{VisitMut, walk_mut},
    codegen::{Codegen, CodegenOptions},
    parser::Parser,
    semantic::SemanticBuilder,
    span::SourceType,
    transformer::{TransformOptions, Transformer},
};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

pub fn compile(path: &Path, source: &str) -> Result<String, String> {
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, SourceType::ts()).parse();
    if !parsed.diagnostics.is_empty() {
        return Err(format!(
            "parse diagnostics in {}: {:?}",
            path.display(),
            parsed.diagnostics
        ));
    }
    let mut program = parsed.program;
    let semantic = SemanticBuilder::new().with_enum_eval(true).build(&program);
    if !semantic.diagnostics.is_empty() {
        return Err(format!(
            "semantic diagnostics in {}: {:?}",
            path.display(),
            semantic.diagnostics
        ));
    }
    let options = TransformOptions::default();
    let transformed = Transformer::new(&arena, path, &options)
        .build_with_scoping(semantic.semantic.into_scoping(), &mut program);
    if !transformed.diagnostics.is_empty() {
        return Err(format!(
            "transform diagnostics in {}: {:?}",
            path.display(),
            transformed.diagnostics
        ));
    }
    Imports(&arena).visit_program(&mut program);
    Ok(Codegen::new()
        .with_options(CodegenOptions {
            comments: oxc::codegen::CommentOptions::disabled(),
            ..CodegenOptions::default()
        })
        .build(&program)
        .code)
}
struct Imports<'a>(&'a Allocator);
impl<'a> Imports<'a> {
    fn rewrite(&self, source: &mut StringLiteral<'a>) {
        let Some(name) = source.value.as_str() else {
            return;
        };
        if name.starts_with('.')
            && let Some(stem) = name.strip_suffix(".ts")
        {
            source.value = self.0.alloc_str(&format!("{stem}.js")).into();
            source.raw = None;
        }
    }
}
impl<'a> VisitMut<'a> for Imports<'a> {
    fn visit_import_declaration(&mut self, node: &mut ImportDeclaration<'a>) {
        self.rewrite(&mut node.source);
        walk_mut::walk_import_declaration(self, node);
    }
    fn visit_export_from_declaration(&mut self, node: &mut ExportFromDeclaration<'a>) {
        self.rewrite(&mut node.source);
        walk_mut::walk_export_from_declaration(self, node);
    }
    fn visit_export_all_declaration(&mut self, node: &mut ExportAllDeclaration<'a>) {
        self.rewrite(&mut node.source);
        walk_mut::walk_export_all_declaration(self, node);
    }
    fn visit_import_expression(&mut self, node: &mut ImportExpression<'a>) {
        if let Expression::StringLiteral(source) = &mut node.source {
            self.rewrite(source);
        }
        walk_mut::walk_import_expression(self, node);
    }
}
fn files(root: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    println!("cargo:rerun-if-changed={}", root.display());
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.is_dir() {
            files(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

fn relative_unix_path(root: &Path, path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    Ok(path
        .strip_prefix(root)?
        .to_string_lossy()
        .replace('\\', "/"))
}

fn build_sdk_modules(root: &Path, out: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let source = root.join("src/plugins/sdk");
    let mut inputs = Vec::new();
    files(&source, &mut inputs)?;
    inputs.sort();

    let mut table =
        String::from("pub(in crate::plugins) const SDK_MODULES: &[(&str, &str)] = &[\n");
    for input in inputs {
        if input.extension().is_none_or(|ext| ext != "ts") {
            continue;
        }
        println!("cargo:rerun-if-changed={}", input.display());
        let id = format!(
            "sdk/{}",
            input
                .strip_prefix(&source)?
                .with_extension("js")
                .to_string_lossy()
                .replace('\\', "/")
        );
        let target = out.join(&id);
        fs::create_dir_all(target.parent().ok_or("missing sdk output parent")?)?;
        fs::write(&target, compile(&input, &fs::read_to_string(&input)?)?)?;
        let target = target.to_string_lossy();
        writeln!(table, "({id:?}, include_str!({target:?})),")?;
    }
    table.push_str("];\n");
    fs::write(out.join("sdk_modules.rs"), table)?;
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    hex::encode(Sha256::digest(bytes))
}

fn build_bundled_magpie(
    root: &Path,
    out: &Path,
    registry: &mut String,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::{Cursor, Write as _};
    use zip::{CompressionMethod, DateTime, ZipWriter, write::SimpleFileOptions};

    let source = root.join("plugins/build-in/magpie");
    let history_path = source.join("hashes.json");
    println!("cargo:rerun-if-changed={}", history_path.display());
    let mut inputs = Vec::new();
    files(&source, &mut inputs)?;
    inputs.sort();

    let mut package_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for input in inputs {
        let rel = relative_unix_path(&source, &input)?;
        if rel == "hashes.json"
            || (rel.starts_with("ui/") && rel != "ui/bundle.js" && !rel.starts_with("ui/assets/"))
        {
            continue;
        }
        println!("cargo:rerun-if-changed={}", input.display());
        if input.extension().is_some_and(|ext| ext == "ts") {
            let compiled = compile(&input, &fs::read_to_string(&input)?)?;
            let js_rel = format!(
                "magpie/{}",
                input
                    .strip_prefix(&source)?
                    .with_extension("js")
                    .to_string_lossy()
                    .replace('\\', "/")
            );
            package_files.insert(js_rel, compiled.into_bytes());
        } else {
            package_files.insert(rel, fs::read(&input)?);
        }
    }

    let manifest_bytes = package_files
        .get("plugin.json")
        .ok_or("bundled magpie package missing plugin.json")?;
    let manifest: serde_json::Value = serde_json::from_slice(manifest_bytes)?;
    let id = manifest
        .get("id")
        .and_then(serde_json::Value::as_str)
        .ok_or("bundled magpie plugin.json missing string id")?;
    let version = manifest
        .get("version")
        .and_then(serde_json::Value::as_str)
        .ok_or("bundled magpie plugin.json missing string version")?;
    // Checked before `hashes.json` is written: a package without its declared
    // entries is not the plugin, and must not replace the hashes of the built one.
    for (entry, key) in [("entry", "/entry"), ("ui.entry", "/ui/entry")] {
        let path = manifest
            .pointer(key)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("bundled magpie plugin.json missing string {entry}"))?;
        if !package_files.contains_key(path) {
            return Err(format!(
                "bundled magpie plugin.json {entry} '{path}' is not built: run `nsh build --release` in plugins/build-in/magpie/ui and copy .nsh/out/bundle.js to ui/bundle.js"
            )
            .into());
        }
    }

    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::default());
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buffer);
        for (rel, bytes) in &package_files {
            writer.start_file(rel, options)?;
            writer.write_all(bytes)?;
        }
        writer.finish()?;
    }

    let archive_path = out.join("magpie.byokplugin");
    fs::write(&archive_path, buffer.into_inner())?;
    let archive_str = archive_path.to_string_lossy();

    let current_hashes: BTreeMap<String, String> = package_files
        .iter()
        .map(|(rel, bytes)| (rel.clone(), sha256_hex(bytes)))
        .collect();
    let history = bundled_history(&history_path, version, &package_files, &current_hashes)?;

    writeln!(registry, "BundledPlugin {{")?;
    writeln!(registry, "    id: {id:?},")?;
    writeln!(registry, "    version: {version:?},")?;
    writeln!(registry, "    archive: include_bytes!({archive_str:?}),")?;
    writeln!(registry, "    history: &[")?;
    for (history_version, hashes) in &history {
        writeln!(registry, "        BundledPluginVersion {{")?;
        writeln!(registry, "            version: {history_version:?},")?;
        writeln!(registry, "            file_hashes: &[")?;
        for (rel, digest) in hashes {
            writeln!(registry, "                ({rel:?}, {digest:?}),")?;
        }
        writeln!(registry, "            ],")?;
        writeln!(registry, "        }},")?;
    }
    writeln!(registry, "    ],")?;
    writeln!(registry, "}},")?;
    Ok(())
}

fn bundled_history(
    path: &Path,
    current_version: &str,
    package_files: &BTreeMap<String, Vec<u8>>,
    current_hashes: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, BTreeMap<String, String>>, Box<dyn std::error::Error>> {
    let mut history: BTreeMap<String, BTreeMap<String, String>> = match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(error) => return Err(error.into()),
    };
    // 0.0.1 is the synthetic previous bundled version: current package files
    // with `plugin.json` rewritten. Real shipped versions are appended under
    // their own keys and are not overwritten here.
    let mut older_manifest: serde_json::Value = serde_json::from_slice(
        package_files
            .get("plugin.json")
            .ok_or("bundled magpie package missing plugin.json")?,
    )?;
    older_manifest["version"] = serde_json::json!("0.0.1");
    let older_bytes = serde_json::to_vec(&older_manifest)?;
    let mut older = current_hashes.clone();
    older.insert("plugin.json".into(), sha256_hex(&older_bytes));
    history.insert("0.0.1".into(), older);
    history.insert(current_version.to_owned(), current_hashes.clone());
    let serialized = format!("{}\n", serde_json::to_string_pretty(&history)?);
    if fs::read_to_string(path).ok().as_deref() != Some(serialized.as_str()) {
        fs::write(path, serialized)?;
    }
    Ok(history)
}

pub fn build() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?);
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    build_sdk_modules(&root, &out)?;

    let mut bundled = String::from(
        "#[derive(Clone, Copy, Debug)]\n\
         pub(in crate::plugins) struct BundledPluginVersion {\n\
             pub version: &'static str,\n\
             pub file_hashes: &'static [(&'static str, &'static str)],\n\
         }\n\
         #[derive(Clone, Copy, Debug)]\n\
         pub(in crate::plugins) struct BundledPlugin {\n\
             pub id: &'static str,\n\
             pub version: &'static str,\n\
             pub archive: &'static [u8],\n\
             pub history: &'static [BundledPluginVersion],\n\
         }\n\
         impl BundledPlugin {\n\
             pub fn hashes_for(&self, version: &str) -> Option<&'static [(&'static str, &'static str)]> {\n\
                 self.history.iter().find(|item| item.version == version).map(|item| item.file_hashes)\n\
             }\n\
         }\n\
         pub(in crate::plugins) const BUNDLED_PLUGINS: &[BundledPlugin] = &[\n",
    );
    build_bundled_magpie(&root, &out, &mut bundled)?;
    bundled.push_str("];\n");
    fs::write(out.join("bundled_plugins.rs"), bundled)?;
    Ok(())
}
