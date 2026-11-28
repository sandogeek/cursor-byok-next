//! Embedded built-in Magpie `.byokplugin` archive and verified file-hash history.

/// File-level SHA-256 table for one shipped version of a bundled plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BundledPluginVersion {
    /// Plugin manifest version string.
    pub version: &'static str,
    /// Sorted `(relative_path, sha256_hex)` pairs for all package files.
    pub file_hashes: &'static [(&'static str, &'static str)],
}

/// Embedded `.byokplugin` package and its verified historical file hashes.
#[derive(Clone, Copy, Debug)]
pub struct BundledPlugin {
    /// Manifest plugin identifier.
    pub id: &'static str,
    /// Current bundled manifest version.
    pub version: &'static str,
    /// Deterministic `.byokplugin` ZIP archive bytes.
    pub archive: &'static [u8],
    /// Verified shipped file-hash tables (plus the active local build version).
    pub history: &'static [BundledPluginVersion],
}

impl BundledPlugin {
    /// Returns the expected `(relative_path, sha256_hex)` pairs for `version`, if known.
    pub fn hashes_for(&self, version: &str) -> Option<&'static [(&'static str, &'static str)]> {
        self.history
            .iter()
            .find(|item| item.version == version)
            .map(|item| item.file_hashes)
    }
}

include!(concat!(env!("OUT_DIR"), "/bundled_plugins.rs"));
