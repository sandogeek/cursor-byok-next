//! Resolves host SDK modules from the compiled static table and plugin
//! modules strictly inside a single package directory on disk.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(test)]
use std::collections::HashMap;

use rquickjs::{
    Ctx, Module,
    loader::{Loader, Resolver},
    module::Declared,
};

use super::super::{Result, manifest};

include!(concat!(env!("OUT_DIR"), "/sdk_modules.rs"));

const MAX_MODULE_BYTES: u64 = 16 * 1024 * 1024;
const ALLOWED_SDK_MODULES: &[&str] = &["plugin", "provider", "model", "resource", "host"];

#[derive(Clone, Debug)]
pub(crate) struct Modules {
    inner: Arc<ModuleSource>,
}

#[derive(Debug)]
enum ModuleSource {
    PackageDir {
        root: PathBuf,
        allowed: HashSet<String>,
    },
    #[cfg(test)]
    InMemory(HashMap<String, String>),
}

impl Modules {
    pub(crate) fn package(
        root: &Path,
        package_files: impl IntoIterator<Item = String>,
    ) -> Result<Self> {
        let canonical = fs::canonicalize(root)?;
        let allowed = package_files
            .into_iter()
            .filter(|rel| {
                Path::new(rel)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
            })
            .map(|rel| crate::plugins::plugin_fs::fold_path_key(&rel))
            .collect();
        Ok(Self {
            inner: Arc::new(ModuleSource::PackageDir {
                root: canonical,
                allowed,
            }),
        })
    }

    #[cfg(test)]
    pub(crate) fn in_memory<'a>(entries: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let map = entries
            .into_iter()
            .map(|(id, source)| (id.to_owned(), source.to_owned()))
            .collect();
        Self {
            inner: Arc::new(ModuleSource::InMemory(map)),
        }
    }

    pub fn sdk_source(name: &str) -> Option<&'static str> {
        SDK_MODULES
            .iter()
            .find(|(id, _)| *id == name)
            .map(|(_, source)| *source)
    }

    pub fn source(&self, name: &str) -> Option<String> {
        match &*self.inner {
            ModuleSource::PackageDir { root, allowed } => {
                if name.starts_with("sdk/") {
                    Self::sdk_source(name).map(str::to_owned)
                } else {
                    read_package_module(root, allowed, name)
                }
            }
            #[cfg(test)]
            ModuleSource::InMemory(map) => map
                .get(name)
                .cloned()
                .or_else(|| Self::sdk_source(name).map(str::to_owned)),
        }
    }

    fn has_package_module(&self, name: &str) -> bool {
        match &*self.inner {
            ModuleSource::PackageDir { root, allowed } => {
                resolve_package_file(root, allowed, name).is_some()
            }
            #[cfg(test)]
            ModuleSource::InMemory(map) => map.contains_key(name),
        }
    }

    pub fn resolve(&self, base: &str, name: &str) -> Option<String> {
        let id = if let Some(suffix) = name.strip_prefix("cursor-byok-next:") {
            if !ALLOWED_SDK_MODULES.contains(&suffix) {
                return None;
            }
            let sdk_id = format!("sdk/{suffix}.js");
            return Self::sdk_source(&sdk_id).map(|_| sdk_id);
        } else if name.starts_with("./") || name.starts_with("../") {
            let mut parts: Vec<&str> = match base.rsplit_once('/') {
                Some((dir, _)) => dir.split('/').collect(),
                None => Vec::new(),
            };
            for part in name.split('/') {
                match part {
                    "." => {}
                    ".." => {
                        parts.pop()?;
                    }
                    "" => return None,
                    value => parts.push(value),
                }
            }
            let candidate = parts.join("/");
            if base.starts_with("sdk/") {
                return Self::sdk_source(&candidate).map(|_| candidate);
            }
            if candidate.starts_with("sdk/") {
                return None;
            }
            candidate
        } else if (base == "sdk/collect.js" || base == "sdk/worker.js")
            && !name.starts_with("sdk/")
            && manifest::is_safe_relative_path(name)
        {
            name.to_owned()
        } else {
            return None;
        };

        self.has_package_module(&id).then_some(id)
    }
}

fn resolve_package_file(root: &Path, allowed: &HashSet<String>, rel: &str) -> Option<PathBuf> {
    if !manifest::is_safe_relative_path(rel) {
        return None;
    }
    if Path::new(rel).extension().and_then(|ext| ext.to_str()) != Some("js") {
        return None;
    }
    if !allowed.contains(&crate::plugins::plugin_fs::fold_path_key(rel)) {
        return None;
    }
    let mut cursor = root.to_path_buf();
    for part in rel.split('/') {
        cursor.push(part);
        let meta = fs::symlink_metadata(&cursor).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
    }
    let meta = fs::symlink_metadata(&cursor).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_MODULE_BYTES {
        return None;
    }
    let canonical = fs::canonicalize(&cursor).ok()?;
    canonical.starts_with(root).then_some(canonical)
}

fn read_package_module(root: &Path, allowed: &HashSet<String>, rel: &str) -> Option<String> {
    let path = resolve_package_file(root, allowed, rel)?;
    fs::read_to_string(path).ok()
}

impl Resolver for Modules {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<rquickjs::loader::ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        Modules::resolve(self, base, name).ok_or_else(|| rquickjs::Error::new_resolving(base, name))
    }
}

impl Loader for Modules {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<rquickjs::loader::ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, Declared>> {
        let source = self
            .source(name)
            .ok_or_else(|| rquickjs::Error::new_loading(name))?;
        Module::declare(ctx.clone(), name, source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_loader_allows_relative_and_sdk_and_denies_escapes_or_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let pkg = temp.path().join("pkg");
        fs::create_dir_all(pkg.join("sub")).unwrap();
        fs::create_dir_all(pkg.join("data")).unwrap();
        fs::write(pkg.join("main.js"), "export const ok = 1;").unwrap();
        fs::write(pkg.join("sub/helper.js"), "export const h = 2;").unwrap();
        fs::write(pkg.join("data/injected.js"), "export const injected = 3;").unwrap();
        fs::write(temp.path().join("outside.js"), "export const bad = 3;").unwrap();

        let loader = Modules::package(&pkg, ["main.js".into(), "sub/helper.js".into()]).unwrap();
        assert_eq!(
            loader.resolve("main.js", "./sub/helper.js"),
            Some("sub/helper.js".into())
        );
        assert_eq!(
            loader.resolve("sub/helper.js", "../main.js"),
            Some("main.js".into())
        );
        assert_eq!(
            loader.resolve("main.js", "cursor-byok-next:plugin"),
            Some("sdk/plugin.js".into())
        );
        assert_eq!(
            loader.resolve("sdk/collect.js", "main.js"),
            Some("main.js".into())
        );

        assert!(loader.resolve("main.js", "../outside.js").is_none());
        assert!(loader.resolve("main.js", "./data/injected.js").is_none());
        assert!(loader.source("data/injected.js").is_none());
        assert!(loader.resolve("main.js", "../../sdk/worker.js").is_none());
        assert!(loader.resolve("main.js", "sdk/worker.js").is_none());
        assert!(
            loader
                .resolve("main.js", "cursor-byok-next:unknown")
                .is_none()
        );

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(temp.path().join("outside.js"), pkg.join("link.js"))
                .unwrap();
            assert!(loader.resolve("main.js", "./link.js").is_none());
            assert!(loader.source("link.js").is_none());
        }
    }
}
