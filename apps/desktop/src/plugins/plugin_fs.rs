//! Sandboxed per-plugin filesystem (`context.fs`): confined strictly to
//! `plugins/<id>/`, refusing symlinks and traversal, keeping package files
//! read-only, writing atomically, and enforcing a 100 MiB writable quota.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Write as _},
    path::{Path, PathBuf},
    sync::Arc,
};

use parking_lot::Mutex;
use serde::Serialize;
use unicode_normalization::UnicodeNormalization as _;
use uuid::Uuid;

use super::{Error, Result, manifest};

pub(crate) const DEFAULT_PLUGIN_QUOTA_BYTES: u64 = 100 * 1024 * 1024;
const MAX_READ_BYTES: u64 = 16 * 1024 * 1024;
const TEMP_PREFIX: &str = ".fs-tmp-";
const SCRIPT_EXTENSIONS: &[&str] = &["js", "mjs", "cjs"];

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FsEntry {
    pub name: String,
    pub kind: FsEntryKind,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FsEntryKind {
    File,
    Directory,
}

#[derive(Debug)]
struct PluginFsQuota {
    used: Mutex<Option<u64>>,
    write: Mutex<()>,
}

#[derive(Clone, Debug)]
pub(crate) struct PluginFs {
    package_dir: PathBuf,
    readonly_paths: HashSet<String>,
    readonly_prefixes: Vec<String>,
    quota_bytes: u64,
    quota: Arc<PluginFsQuota>,
}

impl PluginFs {
    pub(crate) fn new(
        package_dir: PathBuf,
        readonly_paths: HashSet<String>,
        readonly_prefixes: Vec<String>,
    ) -> Self {
        Self {
            package_dir,
            readonly_paths: fold_path_set(readonly_paths),
            readonly_prefixes: fold_prefixes(readonly_prefixes),
            quota_bytes: DEFAULT_PLUGIN_QUOTA_BYTES,
            quota: Arc::new(PluginFsQuota {
                used: Mutex::new(None),
                write: Mutex::new(()),
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_quota(mut self, quota_bytes: u64) -> Self {
        self.quota_bytes = quota_bytes;
        self
    }

    pub(crate) fn read_text(&self, rel: &str) -> Result<String> {
        let bytes = self.read_bytes(rel)?;
        String::from_utf8(bytes)
            .map_err(|_| Error::Config(format!("plugin file '{rel}' is not valid UTF-8")))
    }

    pub(crate) fn read_bytes(&self, rel: &str) -> Result<Vec<u8>> {
        let target = self.resolve_existing_path(rel)?;
        let meta = fs::symlink_metadata(&target)?;
        if !meta.file_type().is_file() {
            return Err(Error::Config(format!(
                "plugin path '{rel}' is not a regular file"
            )));
        }
        if meta.len() > MAX_READ_BYTES {
            return Err(Error::Config(format!(
                "plugin file '{rel}' exceeds maximum readable size"
            )));
        }
        Ok(fs::read(&target)?)
    }

    pub(crate) fn write_text(&self, rel: &str, text: &str) -> Result<()> {
        self.write_bytes(rel, text.as_bytes())
    }

    pub(crate) fn write_bytes(&self, rel: &str, bytes: &[u8]) -> Result<()> {
        let normalized = validate_rel_path(rel)?;
        if is_script_path(&normalized) {
            return Err(Error::Config(format!(
                "denied: writing executable script '{normalized}' is forbidden"
            )));
        }
        if self.is_readonly(&normalized) {
            return Err(Error::Config(format!(
                "denied: plugin package file '{normalized}' is read-only"
            )));
        }
        let canonical_root = self.canonical_root()?;
        Self::check_no_symlink_along(&canonical_root, &normalized)?;
        let target = canonical_root.join(&normalized);
        if let Ok(meta) = fs::symlink_metadata(&target)
            && meta.file_type().is_dir()
        {
            return Err(Error::Config(format!(
                "plugin path '{normalized}' is a directory"
            )));
        }

        let _write = self.quota.write.lock();
        let current_size = fs::symlink_metadata(&target)
            .ok()
            .filter(|meta| meta.file_type().is_file())
            .map_or(0, |meta| meta.len());
        let new_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let used = self.cached_writable_bytes(&canonical_root)?;
        let projected = used.saturating_sub(current_size).saturating_add(new_len);
        if projected > self.quota_bytes {
            return Err(Error::Config(
                "quota_exceeded: plugin directory storage quota exceeded".into(),
            ));
        }

        let parent = target
            .parent()
            .ok_or_else(|| Error::Storage("missing plugin file parent".into()))?;
        fs::create_dir_all(parent)?;
        Self::ensure_dir_within_root(&canonical_root, parent)?;

        let temp = parent.join(format!("{TEMP_PREFIX}{}", Uuid::new_v4()));
        if let Err(error) = write_then_sync(&temp, bytes) {
            let _ = fs::remove_file(&temp);
            return Err(error.into());
        }
        if let Err(error) = fs::rename(&temp, &target) {
            let _ = fs::remove_file(&temp);
            return Err(error.into());
        }
        self.store_used(projected);
        Ok(())
    }

    pub(crate) fn list(&self, rel: &str) -> Result<Vec<FsEntry>> {
        let canonical_root = self.canonical_root()?;
        let target_dir = if rel.is_empty() || rel == "." {
            canonical_root
        } else {
            let normalized = validate_rel_path(rel)?;
            Self::check_no_symlink_along(&canonical_root, &normalized)?;
            let dir = canonical_root.join(&normalized);
            Self::ensure_dir_within_root(&canonical_root, &dir)?;
            dir
        };

        let mut entries = Vec::new();
        for item in fs::read_dir(&target_dir)? {
            let item = item?;
            let file_name = item.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if name.starts_with(TEMP_PREFIX) {
                continue;
            }
            let path = item.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let kind = if meta.file_type().is_dir() {
                FsEntryKind::Directory
            } else if meta.file_type().is_file() {
                FsEntryKind::File
            } else {
                continue;
            };
            entries.push(FsEntry {
                name: name.to_owned(),
                kind,
                size: if kind == FsEntryKind::File {
                    meta.len()
                } else {
                    0
                },
            });
        }
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(entries)
    }

    pub(crate) fn mkdir(&self, rel: &str) -> Result<()> {
        let normalized = validate_rel_path(rel)?;
        if self.is_readonly(&normalized) {
            return Err(Error::Config(format!(
                "denied: plugin package path '{normalized}' is read-only"
            )));
        }
        let canonical_root = self.canonical_root()?;
        Self::check_no_symlink_along(&canonical_root, &normalized)?;
        let target = canonical_root.join(&normalized);
        fs::create_dir_all(&target)?;
        Self::ensure_dir_within_root(&canonical_root, &target)?;
        Ok(())
    }

    pub(crate) fn remove(&self, rel: &str) -> Result<()> {
        let normalized = validate_rel_path(rel)?;
        if self.is_readonly(&normalized) {
            return Err(Error::Config(format!(
                "denied: plugin package file '{normalized}' is read-only"
            )));
        }
        let canonical_root = self.canonical_root()?;
        Self::check_no_symlink_along(&canonical_root, &normalized)?;
        let target = canonical_root.join(&normalized);
        let meta = match fs::symlink_metadata(&target) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        if meta.file_type().is_symlink() {
            return Err(Error::Config(
                "denied: symlink removal outside sandbox is forbidden".into(),
            ));
        }
        if meta.file_type().is_dir() {
            if self.directory_contains_readonly(&normalized) {
                return Err(Error::Config(format!(
                    "denied: directory '{normalized}' contains read-only package files"
                )));
            }
            Self::ensure_dir_within_root(&canonical_root, &target)?;
            fs::remove_dir_all(&target)?;
        } else if meta.file_type().is_file() {
            let parent = target
                .parent()
                .ok_or_else(|| Error::Storage("missing plugin file parent".into()))?;
            Self::ensure_dir_within_root(&canonical_root, parent)?;
            fs::remove_file(&target)?;
        }
        self.quota.used.lock().take();
        Ok(())
    }

    pub(crate) fn exists(&self, rel: &str) -> Result<bool> {
        let normalized = validate_rel_path(rel)?;
        let canonical_root = self.canonical_root()?;
        Self::check_no_symlink_along(&canonical_root, &normalized)?;
        let target = canonical_root.join(&normalized);
        match fs::symlink_metadata(&target) {
            Ok(meta) => Ok(!meta.file_type().is_symlink()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn is_readonly(&self, rel: &str) -> bool {
        let folded = fold_path_key(rel);
        if self.readonly_paths.contains(&folded) {
            return true;
        }
        self.readonly_prefixes
            .iter()
            .any(|prefix| folded == prefix.trim_end_matches('/') || folded.starts_with(prefix))
    }

    fn directory_contains_readonly(&self, dir_rel: &str) -> bool {
        let folded = fold_path_key(dir_rel);
        let prefix = format!("{folded}/");
        self.readonly_paths
            .iter()
            .any(|item| item == &folded || item.starts_with(&prefix))
            || self
                .readonly_prefixes
                .iter()
                .any(|ro_prefix| ro_prefix.starts_with(&prefix) || prefix.starts_with(ro_prefix))
    }

    pub(crate) fn resolve_existing_dir(&self, rel: &str) -> Result<PathBuf> {
        let canonical = self.resolve_existing_path(rel)?;
        let meta = fs::symlink_metadata(&canonical)?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(Error::Config(format!(
                "plugin path '{rel}' is not a directory"
            )));
        }
        Ok(canonical)
    }

    fn canonical_root(&self) -> Result<PathBuf> {
        let meta = fs::symlink_metadata(&self.package_dir)?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(Error::Config(
                "plugin package root must be a directory".into(),
            ));
        }
        Ok(fs::canonicalize(&self.package_dir)?)
    }

    fn resolve_existing_path(&self, rel: &str) -> Result<PathBuf> {
        let normalized = validate_rel_path(rel)?;
        let canonical_root = self.canonical_root()?;
        Self::check_no_symlink_along(&canonical_root, &normalized)?;
        let target = canonical_root.join(&normalized);
        let canonical = fs::canonicalize(&target)?;
        if !canonical.starts_with(&canonical_root) {
            return Err(Error::Config(format!(
                "denied: path '{rel}' escapes plugin directory"
            )));
        }
        Ok(canonical)
    }

    fn check_no_symlink_along(root: &Path, rel: &str) -> Result<()> {
        let mut cursor = root.to_path_buf();
        let parts: Vec<&str> = rel.split('/').collect();
        for (idx, part) in parts.iter().enumerate() {
            cursor.push(part);
            match fs::symlink_metadata(&cursor) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(Error::Config(format!(
                            "denied: symlink component forbidden in '{rel}'"
                        )));
                    }
                    if idx + 1 < parts.len() && !meta.file_type().is_dir() {
                        return Err(Error::Config(format!(
                            "invalid parent component in plugin path '{rel}'"
                        )));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn ensure_dir_within_root(root: &Path, dir: &Path) -> Result<()> {
        let canonical = fs::canonicalize(dir)?;
        if !canonical.starts_with(root) || !fs::symlink_metadata(&canonical)?.file_type().is_dir() {
            return Err(Error::Config(
                "denied: plugin directory escaped sandbox".into(),
            ));
        }
        Ok(())
    }

    fn cached_writable_bytes(&self, canonical_root: &Path) -> Result<u64> {
        if let Some(used) = *self.quota.used.lock() {
            return Ok(used);
        }
        let used = self.sum_writable(canonical_root, canonical_root)?;
        self.store_used(used);
        Ok(used)
    }

    fn store_used(&self, used: u64) {
        *self.quota.used.lock() = Some(used);
    }

    fn sum_writable(&self, root: &Path, current: &Path) -> Result<u64> {
        let mut total: u64 = 0;
        for entry in fs::read_dir(current)? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with(TEMP_PREFIX) {
                continue;
            }
            if meta.file_type().is_dir() {
                total = total.saturating_add(self.sum_writable(root, &path)?);
            } else if meta.file_type().is_file() {
                let rel = path
                    .strip_prefix(root)
                    .map_err(|_| Error::Storage("path walk escaped plugin dir".into()))?
                    .to_string_lossy()
                    .replace('\\', "/");
                if !self.is_readonly(&rel) {
                    total = total.saturating_add(meta.len());
                }
            }
        }
        Ok(total)
    }
}

fn validate_rel_path(rel: &str) -> Result<String> {
    if !manifest::is_safe_relative_path(rel) {
        return Err(Error::Config(format!(
            "denied: invalid relative plugin path '{rel}'"
        )));
    }
    if rel
        .split('/')
        .any(|segment| segment.starts_with(TEMP_PREFIX))
    {
        return Err(Error::Config(
            "denied: reserved temporary filename inside plugin directory".into(),
        ));
    }
    Ok(rel.to_owned())
}

pub(crate) fn fold_path_key(rel: &str) -> String {
    rel.nfc().collect::<String>().to_ascii_lowercase()
}

fn fold_path_set(paths: HashSet<String>) -> HashSet<String> {
    paths.into_iter().map(|path| fold_path_key(&path)).collect()
}

fn fold_prefixes(prefixes: Vec<String>) -> Vec<String> {
    prefixes
        .into_iter()
        .map(|prefix| {
            let folded = fold_path_key(prefix.trim_end_matches('/'));
            format!("{folded}/")
        })
        .collect()
}

fn is_script_path(rel: &str) -> bool {
    Path::new(rel)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            SCRIPT_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn write_then_sync(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_fs(root: &Path) -> PluginFs {
        let mut ro = HashSet::from([
            "plugin.json".to_owned(),
            "main.js".to_owned(),
            "ui/bundle.js".to_owned(),
            "assets/icon.svg".to_owned(),
        ]);
        ro.insert("extra/locked.txt".to_owned());
        PluginFs::new(root.to_path_buf(), ro, vec!["ui/assets/".to_owned()])
    }

    #[test]
    fn confines_paths_blocks_symlinks_and_protects_readonly_package_files() {
        let temp = tempfile::tempdir().unwrap();
        let pkg = temp.path().join("pkg");
        let outside = temp.path().join("secret.txt");
        fs::create_dir_all(pkg.join("ui/assets")).unwrap();
        fs::create_dir_all(pkg.join("extra")).unwrap();
        fs::write(&outside, b"host secret").unwrap();
        fs::write(pkg.join("plugin.json"), b"{}").unwrap();
        fs::write(pkg.join("main.js"), b"export default {};").unwrap();
        fs::write(pkg.join("ui/bundle.js"), b"").unwrap();
        fs::write(pkg.join("ui/assets/logo.svg"), b"<svg/>").unwrap();
        fs::write(pkg.join("extra/locked.txt"), b"locked").unwrap();

        let pfs = test_fs(&pkg);

        // Traversal and absolute paths rejected.
        for bad in ["../secret.txt", "/etc/passwd", "a\\b.txt", "C:evil.txt", ""] {
            assert!(pfs.read_text(bad).is_err(), "{bad}");
            assert!(pfs.write_text(bad, "x").is_err(), "{bad}");
            assert!(pfs.remove(bad).is_err(), "{bad}");
        }

        // Package files are read-only and cannot be overwritten or deleted.
        for locked in [
            "plugin.json",
            "main.js",
            "ui/bundle.js",
            "ui/assets/logo.svg",
            "extra/locked.txt",
        ] {
            assert!(pfs.write_text(locked, "tampered").is_err(), "{locked}");
            assert!(pfs.remove(locked).is_err(), "{locked}");
        }
        assert!(pfs.remove("extra").is_err());

        // Symlink inside package pointing outside is rejected.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, pkg.join("escape.txt")).unwrap();
            assert!(pfs.read_text("escape.txt").is_err());
            assert!(pfs.write_text("escape.txt", "x").is_err());
            assert!(pfs.exists("escape.txt").is_err());
        }

        // Writable custom data files succeed atomically (text + bytes + list + mkdir + remove).
        pfs.mkdir("data/nested").unwrap();
        pfs.write_text("data/nested/accounts.json", r#"{"count":1}"#)
            .unwrap();
        assert_eq!(
            pfs.read_text("data/nested/accounts.json").unwrap(),
            r#"{"count":1}"#
        );
        pfs.write_bytes("data/blob.bin", &[1, 2, 3, 4]).unwrap();
        assert_eq!(pfs.read_bytes("data/blob.bin").unwrap(), vec![1, 2, 3, 4]);
        assert!(pfs.exists("data/blob.bin").unwrap());

        let entries = pfs.list("data").unwrap();
        assert_eq!(entries.len(), 2);
        pfs.remove("data").unwrap();
        assert!(!pfs.exists("data").unwrap());
    }

    #[test]
    fn rejects_case_folded_package_file_writes_and_script_extensions() {
        let temp = tempfile::tempdir().unwrap();
        let pkg = temp.path().join("pkg");
        fs::create_dir_all(pkg.join("ui/assets")).unwrap();
        fs::write(pkg.join("plugin.json"), b"{}").unwrap();
        fs::write(pkg.join("main.js"), b"export default {};").unwrap();
        fs::write(pkg.join("ui/bundle.js"), b"").unwrap();
        fs::write(pkg.join("ui/assets/logo.svg"), b"<svg/>").unwrap();
        let pfs = test_fs(&pkg);

        assert!(pfs.write_text("PLUGIN.JSON", "{}").is_err());
        assert!(pfs.remove("Ui/Bundle.js").is_err());
        assert!(pfs.write_text("UI/ASSETS/x", "x").is_err());
        assert!(pfs.write_text("data/a.js", "export default 1;").is_err());
        assert!(pfs.write_text("data/a.mjs", "export default 1;").is_err());
        pfs.write_text("data/notes.txt", "ok").unwrap();
    }

    #[test]
    fn enforces_writable_quota_excluding_readonly_package_files() {
        let temp = tempfile::tempdir().unwrap();
        let pkg = temp.path().join("pkg");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("plugin.json"), vec![b'x'; 500]).unwrap();
        fs::write(pkg.join("main.js"), b"").unwrap();
        fs::write(pkg.join("ui/bundle.js"), b"").ok();
        fs::write(pkg.join("assets/icon.svg"), b"").ok();

        let pfs = test_fs(&pkg).with_quota(16);
        pfs.write_bytes("a.bin", &[1; 10]).unwrap();
        // Overwriting with 16 bytes fits quota because previous 10 bytes are replaced.
        pfs.write_bytes("a.bin", &[2; 16]).unwrap();
        // Adding 1 more byte in another file exceeds quota -> `quota_exceeded`.
        let err = pfs.write_bytes("b.bin", &[3]).unwrap_err().to_string();
        assert!(err.contains("quota_exceeded"), "{err}");
    }
}
