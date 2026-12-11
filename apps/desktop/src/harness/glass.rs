//! Scoped Cursor Glass launcher, desktop/Dock shortcut, and daemon health probe.
//!
//! Cursor Glass's `grok-agents` (`agent-host-daemon`) ignores `settings.json`
//! and only reads `HTTPS_PROXY` / `HTTP_PROXY` inherited from Cursor's process
//! tree (`engine.cjs` copies those variables into launchd / systemd / detached
//! `node.exe`). Instead of polluting the global GUI session (`launchctl setenv`
//! or `HKCU\Environment`), this module injects the proxy strictly into the
//! launched Cursor process tree:
//! - macOS: pre-reads the user's login+interactive shell environment so `PATH`
//!   and developer toolchains stay intact, force-overrides proxy/CA variables,
//!   and sets a non-empty `TERM` so Cursor's `host.cjs` does not re-run
//!   `resolvedShellEnv()` and clobber `HTTPS_PROXY` with `~/.zshrc`.
//! - Windows / Linux: inherits the user environment and force-overrides proxy
//!   and CA variables directly on the spawned Cursor process.
//! - Shortcut: installs a per-user launcher (`~/Applications/Grok Build BYOK.app`
//!   on macOS, Desktop `Grok Build BYOK.lnk` on Windows, `~/.local/share/applications/grok-build-byok.desktop`
//!   on Linux) that reads `harness.json` dynamically so port changes never go stale.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use serde::Serialize;

use super::{Error, Result, TakeoverIntent, process};

const HTTPS_PROXY: &str = "HTTPS_PROXY";
const HTTP_PROXY: &str = "HTTP_PROXY";
const HTTPS_PROXY_LOWER: &str = "https_proxy";
const HTTP_PROXY_LOWER: &str = "http_proxy";
const ALL_PROXY: &str = "ALL_PROXY";
const ALL_PROXY_LOWER: &str = "all_proxy";
const NO_PROXY: &str = "NO_PROXY";
const NO_PROXY_LOWER: &str = "no_proxy";
const NODE_USE_SYSTEM_CA: &str = "NODE_USE_SYSTEM_CA";
const NODE_EXTRA_CA_CERTS: &str = "NODE_EXTRA_CA_CERTS";
#[cfg(any(test, target_os = "macos"))]
const TERM_VAR: &str = "TERM";
#[cfg(any(test, target_os = "macos"))]
const DEFAULT_TERM: &str = "xterm-256color";

#[cfg(any(test, target_os = "macos"))]
const ENV_START_MARKER: &str = "__CURSOR_BYOK_ENV_START__";
#[cfg(any(test, target_os = "macos"))]
const ENV_END_MARKER: &str = "__CURSOR_BYOK_ENV_END__";
#[cfg(target_os = "macos")]
const SHELL_ENV_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

#[cfg(target_os = "macos")]
const MACOS_APP_NAME: &str = "Grok Build BYOK.app";
#[cfg(any(test, target_os = "macos"))]
const MACOS_LAUNCHER_NAME: &str = "cursor-byok-launcher";
#[cfg(any(test, target_os = "macos"))]
const MACOS_BUNDLE_ID: &str = "dev.cursorbyoknext.cursor-launcher";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x0000_0008;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Live health of Cursor Glass's background daemon relative to this app's proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GlassHealth {
    /// Cursor takeover is off.
    Disabled,
    /// Takeover is on and the proxy has observed live Glass daemon requests.
    Proxied,
    /// Takeover is on and either Cursor was launched by this app with proxy env
    /// or no Glass daemon is running yet.
    Ready,
    /// Takeover is on and a Glass daemon is running, but Cursor was neither
    /// launched by this app nor has any Glass traffic been observed on the proxy.
    Untracked,
}

/// Snapshot of Cursor Glass proxy readiness, daemon liveness, and shortcut state.
#[expect(
    clippy::struct_excessive_bools,
    reason = "four independent Glass status booleans serialized 1:1 to the TSX boundary"
)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GlassStatus {
    pub health: GlassHealth,
    pub daemon_running: bool,
    pub daemon_pid: Option<u32>,
    pub launched_with_proxy: bool,
    pub last_seen_ms: Option<i64>,
    pub cursor_installed: bool,
    pub shortcut_supported: bool,
    pub shortcut_installed: bool,
    pub shortcut_path: Option<String>,
}

/// Runtime signals combined with filesystem probes to compute [`GlassStatus`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GlassProbe {
    pub(super) proxy_running: bool,
    pub(super) launched_with_proxy: bool,
    pub(super) last_seen_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ShortcutTarget {
    #[cfg(any(test, target_os = "macos"))]
    MacosApp(PathBuf),
    #[cfg(any(test, target_os = "windows"))]
    WindowsDesktop {
        lnk_path: PathBuf,
        vbs_path: PathBuf,
    },
    #[cfg(any(test, target_os = "linux"))]
    LinuxDesktop {
        desktop_file: PathBuf,
        launcher_script: PathBuf,
    },
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    Unsupported,
}

/// Manages scoped Cursor launching, desktop/Dock shortcut installation, and
/// Glass daemon probing.
#[derive(Clone, Debug)]
pub struct GlassStore {
    data_dir: PathBuf,
    daemon_pid_file: PathBuf,
    shortcut: ShortcutTarget,
    cursor_override: Option<PathBuf>,
}

impl GlassStore {
    /// Production paths under `data_dir`, `~/.grok/agent-host-daemon/molten-daemon.pid`,
    /// and the platform desktop/Dock shortcut target.
    pub fn managed(data_dir: PathBuf) -> Result<Self> {
        let home = dirs::home_dir()
            .ok_or_else(|| Error::Config("cannot resolve the user home directory".into()))?;
        let shortcut = default_shortcut_target(&home, &data_dir);
        Ok(Self {
            data_dir,
            daemon_pid_file: home
                .join(".grok")
                .join("agent-host-daemon")
                .join("molten-daemon.pid"),
            shortcut,
            cursor_override: None,
        })
    }

    /// Explicit paths for unit tests, never touching the user's real home
    /// directory or Cursor installation.
    #[cfg(test)]
    pub(super) fn at(
        data_dir: PathBuf,
        daemon_pid_file: PathBuf,
        shortcut_root: &Path,
        cursor_override: Option<PathBuf>,
    ) -> Self {
        #[cfg(target_os = "macos")]
        let shortcut = ShortcutTarget::MacosApp(shortcut_root.join(MACOS_APP_NAME));
        #[cfg(target_os = "windows")]
        let shortcut = ShortcutTarget::WindowsDesktop {
            lnk_path: shortcut_root.join("Grok Build BYOK.lnk"),
            vbs_path: data_dir.join("cli").join("bin").join("cursor-byok.vbs"),
        };
        #[cfg(target_os = "linux")]
        let shortcut = ShortcutTarget::LinuxDesktop {
            desktop_file: shortcut_root.join("grok-build-byok.desktop"),
            launcher_script: data_dir.join("cli").join("bin").join("cursor-byok"),
        };
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let shortcut = {
            let _ = shortcut_root;
            ShortcutTarget::Unsupported
        };
        Self {
            data_dir,
            daemon_pid_file,
            shortcut,
            cursor_override,
        }
    }

    fn ca_cert_path(&self) -> PathBuf {
        self.data_dir.join("ca").join("ca.crt")
    }

    /// Probes the current Glass daemon and shortcut state and computes [`GlassStatus`].
    #[must_use]
    pub(super) fn status(&self, probe: GlassProbe) -> GlassStatus {
        let daemon_pid = self.probe_daemon_pid();
        let daemon_running = daemon_pid.is_some();
        let health = classify_health(probe, daemon_pid);
        let cursor_installed = self.resolve_cursor_executable(None).is_some();
        let (shortcut_supported, shortcut_installed, shortcut_path) = self.shortcut_state();
        GlassStatus {
            health,
            daemon_running,
            daemon_pid,
            launched_with_proxy: probe.launched_with_proxy,
            last_seen_ms: probe.last_seen_ms,
            cursor_installed,
            shortcut_supported,
            shortcut_installed,
            shortcut_path,
        }
    }

    /// Launches Cursor with proxy and CA environment variables scoped strictly
    /// to the spawned Cursor process tree.
    pub(super) fn launch_cursor(
        &self,
        proxy_url: &str,
        preferred_exe: Option<&Path>,
    ) -> Result<()> {
        if !is_loopback_http_proxy(proxy_url) {
            return Err(Error::Config(
                "the Cursor proxy URL must be a loopback http URL".into(),
            ));
        }
        let exe = self
            .resolve_cursor_executable(preferred_exe)
            .ok_or_else(|| Error::Process("could not locate Cursor on this machine".into()))?;
        let env = build_scoped_cursor_env(proxy_url, &self.ca_cert_path());
        spawn_cursor(&exe, &env)
    }

    /// Installs or removes the desktop / Dock shortcut that dynamically reads
    /// `harness.json` and launches Cursor with the active local proxy env.
    pub(super) fn set_shortcut_installed(&self, intent: TakeoverIntent) -> Result<()> {
        match intent {
            TakeoverIntent::Enabled => self.install_shortcut(),
            TakeoverIntent::Disabled => self.remove_shortcut(),
        }
    }

    fn probe_daemon_pid(&self) -> Option<u32> {
        let raw = fs::read_to_string(&self.daemon_pid_file).ok()?;
        let pid = parse_daemon_pid(&raw)?;
        process::is_pid_alive(pid).then_some(pid)
    }

    fn resolve_cursor_executable(&self, preferred: Option<&Path>) -> Option<PathBuf> {
        if let Some(path) = preferred
            && path.is_file()
        {
            return Some(path.to_path_buf());
        }
        if let Some(override_path) = &self.cursor_override {
            return override_path.is_file().then(|| override_path.clone());
        }
        find_installed_cursor()
    }

    fn shortcut_state(&self) -> (bool, bool, Option<String>) {
        match &self.shortcut {
            #[cfg(any(test, target_os = "macos"))]
            ShortcutTarget::MacosApp(app_dir) => {
                let launcher = app_dir
                    .join("Contents")
                    .join("MacOS")
                    .join(MACOS_LAUNCHER_NAME);
                let plist = app_dir.join("Contents").join("Info.plist");
                (
                    true,
                    launcher.is_file() && plist.is_file(),
                    Some(app_dir.display().to_string()),
                )
            }
            #[cfg(any(test, target_os = "windows"))]
            ShortcutTarget::WindowsDesktop { lnk_path, vbs_path } => (
                true,
                lnk_path.is_file() && vbs_path.is_file(),
                Some(lnk_path.display().to_string()),
            ),
            #[cfg(any(test, target_os = "linux"))]
            ShortcutTarget::LinuxDesktop {
                desktop_file,
                launcher_script,
            } => (
                true,
                desktop_file.is_file() && launcher_script.is_file(),
                Some(desktop_file.display().to_string()),
            ),
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            ShortcutTarget::Unsupported => (false, false, None),
        }
    }

    fn install_shortcut(&self) -> Result<()> {
        let cursor_exe = self
            .resolve_cursor_executable(None)
            .ok_or_else(|| Error::Process("could not locate Cursor on this machine".into()))?;
        match &self.shortcut {
            #[cfg(any(test, target_os = "macos"))]
            ShortcutTarget::MacosApp(app_dir) => {
                install_macos_app_shortcut(app_dir, &self.data_dir, &cursor_exe)
            }
            #[cfg(any(test, target_os = "windows"))]
            ShortcutTarget::WindowsDesktop { lnk_path, vbs_path } => {
                install_windows_shortcut(lnk_path, vbs_path, &self.data_dir, &cursor_exe)
            }
            #[cfg(any(test, target_os = "linux"))]
            ShortcutTarget::LinuxDesktop {
                desktop_file,
                launcher_script,
            } => install_linux_shortcut(desktop_file, launcher_script, &self.data_dir, &cursor_exe),
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            ShortcutTarget::Unsupported => Err(Error::Config(format!(
                "Cursor shortcut installation is unsupported on {}",
                std::env::consts::OS
            ))),
        }
    }

    fn remove_shortcut(&self) -> Result<()> {
        match &self.shortcut {
            #[cfg(any(test, target_os = "macos"))]
            ShortcutTarget::MacosApp(app_dir) => remove_dir_if_exists(app_dir),
            #[cfg(any(test, target_os = "windows"))]
            ShortcutTarget::WindowsDesktop { lnk_path, vbs_path } => {
                remove_file_if_exists(lnk_path)?;
                remove_file_if_exists(vbs_path)
            }
            #[cfg(any(test, target_os = "linux"))]
            ShortcutTarget::LinuxDesktop {
                desktop_file,
                launcher_script,
            } => {
                remove_file_if_exists(desktop_file)?;
                remove_file_if_exists(launcher_script)
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            ShortcutTarget::Unsupported => Ok(()),
        }
    }
}

fn classify_health(probe: GlassProbe, daemon_pid: Option<u32>) -> GlassHealth {
    if !probe.proxy_running {
        return GlassHealth::Disabled;
    }
    if probe.last_seen_ms.is_some() {
        return GlassHealth::Proxied;
    }
    if probe.launched_with_proxy || daemon_pid.is_none() {
        return GlassHealth::Ready;
    }
    GlassHealth::Untracked
}

fn parse_daemon_pid(raw: &str) -> Option<u32> {
    let first = raw.split_whitespace().next()?;
    let pid: u32 = first.parse().ok()?;
    (pid > 0).then_some(pid)
}

fn is_loopback_http_proxy(proxy_url: &str) -> bool {
    let Ok(url) = url::Url::parse(proxy_url) else {
        return false;
    };
    url.scheme() == "http"
        && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "::1"))
        && url.port().is_some()
}

fn default_shortcut_target(home: &Path, data_dir: &Path) -> ShortcutTarget {
    #[cfg(target_os = "macos")]
    {
        let _ = data_dir;
        ShortcutTarget::MacosApp(home.join("Applications").join(MACOS_APP_NAME))
    }
    #[cfg(target_os = "windows")]
    {
        let desktop = dirs::desktop_dir().unwrap_or_else(|| home.join("Desktop"));
        ShortcutTarget::WindowsDesktop {
            lnk_path: desktop.join("Grok Build BYOK.lnk"),
            vbs_path: data_dir.join("cli").join("bin").join("cursor-byok.vbs"),
        }
    }
    #[cfg(target_os = "linux")]
    {
        let apps = dirs::data_local_dir()
            .unwrap_or_else(|| home.join(".local").join("share"))
            .join("applications");
        ShortcutTarget::LinuxDesktop {
            desktop_file: apps.join("grok-build-byok.desktop"),
            launcher_script: data_dir.join("cli").join("bin").join("cursor-byok"),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (home, data_dir);
        ShortcutTarget::Unsupported
    }
}

fn find_installed_cursor() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut candidates = vec![PathBuf::from(
            "/Applications/Cursor.app/Contents/MacOS/Cursor",
        )];
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join("Applications/Cursor.app/Contents/MacOS/Cursor"));
        }
        candidates.into_iter().find(|path| path.is_file())
    }
    #[cfg(target_os = "windows")]
    {
        let mut candidates = Vec::new();
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates.push(PathBuf::from(local).join(r"Programs\cursor\Cursor.exe"));
        }
        if let Ok(program_files) = std::env::var("ProgramFiles") {
            candidates.push(PathBuf::from(program_files).join(r"Cursor\Cursor.exe"));
        }
        candidates.into_iter().find(|path| path.is_file())
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join("cursor");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        [
            PathBuf::from("/usr/share/cursor/cursor"),
            PathBuf::from("/opt/Cursor/cursor"),
        ]
        .into_iter()
        .find(|path| path.is_file())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TermPolicy {
    #[cfg(any(test, target_os = "macos"))]
    EnsureNonEmpty,
    #[cfg(any(test, not(target_os = "macos")))]
    LeaveUnchanged,
}

fn build_scoped_cursor_env(proxy_url: &str, ca_cert_path: &Path) -> BTreeMap<String, String> {
    #[cfg(target_os = "macos")]
    let (mut env, term_policy) = (
        read_macos_login_shell_env().unwrap_or_else(|| std::env::vars().collect()),
        TermPolicy::EnsureNonEmpty,
    );
    #[cfg(not(target_os = "macos"))]
    let (mut env, term_policy): (BTreeMap<String, String>, TermPolicy) =
        (std::env::vars().collect(), TermPolicy::LeaveUnchanged);

    apply_proxy_overrides(&mut env, proxy_url, ca_cert_path, term_policy);
    env
}

fn apply_proxy_overrides(
    env: &mut BTreeMap<String, String>,
    proxy_url: &str,
    ca_cert_path: &Path,
    term_policy: TermPolicy,
) {
    // Force-override every proxy variant so user shell exports cannot win over
    // the local MITM proxy or bypass `*.cursor.sh`.
    for key in [ALL_PROXY, ALL_PROXY_LOWER, NO_PROXY, NO_PROXY_LOWER] {
        env.remove(key);
    }
    for key in [HTTPS_PROXY, HTTP_PROXY, HTTPS_PROXY_LOWER, HTTP_PROXY_LOWER] {
        env.insert(key.to_owned(), proxy_url.to_owned());
    }
    env.insert(NODE_USE_SYSTEM_CA.to_owned(), "1".to_owned());
    env.insert(
        NODE_EXTRA_CA_CERTS.to_owned(),
        ca_cert_path.display().to_string(),
    );
    // On macOS, Cursor's `host.cjs` runs `resolvedShellEnv()` only when `TERM`
    // is absent. Since we already merged the login+interactive shell env above,
    // keeping a non-empty `TERM` prevents Cursor from clobbering `HTTPS_PROXY`
    // back to whatever `~/.zshrc` exports.
    #[cfg(any(test, target_os = "macos"))]
    if term_policy == TermPolicy::EnsureNonEmpty
        && env
            .get(TERM_VAR)
            .is_none_or(|value| value.trim().is_empty())
    {
        env.insert(TERM_VAR.to_owned(), DEFAULT_TERM.to_owned());
    }
    #[cfg(not(any(test, target_os = "macos")))]
    let _ = term_policy;
}

#[cfg(target_os = "macos")]
fn read_macos_login_shell_env() -> Option<BTreeMap<String, String>> {
    let shell = std::env::var("SHELL")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/bin/zsh".to_owned());
    let script = format!("printf '{ENV_START_MARKER}'; /usr/bin/env -0; printf '{ENV_END_MARKER}'");
    let mut child = match Command::new(&shell)
        .args(["-ilc", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!(%error, shell, "could not spawn login shell to read env for Cursor");
            return None;
        }
    };

    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        use std::io::Read as _;
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });

    let deadline = std::time::Instant::now() + SHELL_ENV_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Ok(None) => {
                tracing::warn!(
                    shell,
                    "timed out reading macOS login shell env for Cursor; falling back to inherited env"
                );
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Err(error) => {
                tracing::warn!(%error, shell, "failed waiting on login shell env probe");
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }

    let output = reader.join().ok()?;
    let parsed = extract_nul_env(&output);
    if parsed.is_none() {
        tracing::warn!(
            shell,
            "login shell env output lacked markers; falling back to inherited env"
        );
    }
    parsed
}

#[cfg(any(test, target_os = "macos"))]
fn extract_nul_env(bytes: &[u8]) -> Option<BTreeMap<String, String>> {
    let start_marker = ENV_START_MARKER.as_bytes();
    let end_marker = ENV_END_MARKER.as_bytes();
    let start = find_subslice(bytes, start_marker)? + start_marker.len();
    let tail = &bytes[start..];
    let end = rfind_subslice(tail, end_marker)?;
    let slice = &tail[..end];

    let mut env = BTreeMap::new();
    for entry in slice.split(|&byte| byte == 0) {
        if entry.is_empty() {
            continue;
        }
        let Some(eq) = entry.iter().position(|&byte| byte == b'=') else {
            continue;
        };
        if eq == 0 {
            continue;
        }
        let Ok(key) = std::str::from_utf8(&entry[..eq]) else {
            continue;
        };
        let value = String::from_utf8_lossy(&entry[eq + 1..]).into_owned();
        env.insert(key.to_owned(), value);
    }
    Some(env)
}

#[cfg(any(test, target_os = "macos"))]
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(any(test, target_os = "macos"))]
fn rfind_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .rposition(|window| window == needle)
}

fn spawn_cursor(exe: &Path, env: &BTreeMap<String, String>) -> Result<()> {
    let mut cmd = Command::new(exe);
    cmd.env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    cmd.spawn().map_err(|error| {
        Error::Process(format!(
            "could not launch Cursor at {}: {error}",
            exe.display()
        ))
    })?;
    Ok(())
}

#[cfg(any(test, target_os = "macos", target_os = "linux"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PosixPlatform {
    #[cfg(any(test, target_os = "macos"))]
    Macos,
    #[cfg(any(test, target_os = "linux"))]
    Linux,
}

#[cfg(any(test, target_os = "macos"))]
fn install_macos_app_shortcut(app_dir: &Path, data_dir: &Path, cursor_exe: &Path) -> Result<()> {
    let contents = app_dir.join("Contents");
    let macos_dir = contents.join("MacOS");
    let resources_dir = contents.join("Resources");
    fs::create_dir_all(&macos_dir)?;
    fs::create_dir_all(&resources_dir)?;

    let icon_file = macos_cursor_icon(cursor_exe).and_then(|icon_src| {
        let icon_dst = resources_dir.join("Cursor.icns");
        fs::copy(&icon_src, &icon_dst).ok().map(|_| "Cursor.icns")
    });

    let plist = render_macos_info_plist(icon_file);
    crate::storage::write(&contents.join("Info.plist"), plist.as_bytes())?;

    let launcher_path = macos_dir.join(MACOS_LAUNCHER_NAME);
    let script = render_posix_cursor_launcher(data_dir, cursor_exe, PosixPlatform::Macos);
    crate::storage::write(&launcher_path, script.as_bytes())?;
    set_executable(&launcher_path)?;
    Ok(())
}

#[cfg(any(test, target_os = "macos"))]
fn macos_cursor_icon(cursor_exe: &Path) -> Option<PathBuf> {
    // `<Bundle>.app/Contents/MacOS/Cursor` -> `<Bundle>.app/Contents/Resources/Cursor.icns`
    let contents = cursor_exe.parent()?.parent()?;
    let icon = contents.join("Resources").join("Cursor.icns");
    icon.is_file().then_some(icon)
}

#[cfg(any(test, target_os = "macos"))]
fn render_macos_info_plist(icon_file: Option<&str>) -> String {
    let icon_entry = icon_file.map_or_else(String::new, |icon| {
        format!("  <key>CFBundleIconFile</key>\n  <string>{icon}</string>\n")
    });
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>Grok Build BYOK</string>
  <key>CFBundleExecutable</key>
  <string>{MACOS_LAUNCHER_NAME}</string>
  <key>CFBundleIdentifier</key>
  <string>{MACOS_BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Grok Build BYOK</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>1.0</string>
  <key>CFBundleVersion</key>
  <string>1</string>
  <key>LSUIElement</key>
  <true/>
{icon_entry}</dict>
</plist>
"#
    )
}

#[cfg(any(test, target_os = "macos", target_os = "linux"))]
fn render_posix_cursor_launcher(
    data_dir: &Path,
    cursor_exe: &Path,
    platform: PosixPlatform,
) -> String {
    let quoted_data = shell_quote(&data_dir.display().to_string());
    let quoted_exe = shell_quote(&cursor_exe.display().to_string());
    let (fallback_search, default_shell, shell_flags) = match platform {
        #[cfg(any(test, target_os = "macos"))]
        PosixPlatform::Macos => (
            r#"if [ ! -x "$CURSOR_BIN" ]; then
  for candidate in "/Applications/Cursor.app/Contents/MacOS/Cursor" "$HOME/Applications/Cursor.app/Contents/MacOS/Cursor"; do
    if [ -x "$candidate" ]; then
      CURSOR_BIN="$candidate"
      break
    fi
  done
fi"#,
            "/bin/zsh",
            "-ilc",
        ),
        #[cfg(any(test, target_os = "linux"))]
        PosixPlatform::Linux => (
            r#"if [ ! -x "$CURSOR_BIN" ]; then
  for candidate in "$(command -v cursor 2>/dev/null || true)" "/usr/share/cursor/cursor" "/opt/Cursor/cursor"; do
    if [ -n "$candidate" ] && [ -x "$candidate" ]; then
      CURSOR_BIN="$candidate"
      break
    fi
  done
fi"#,
            "/bin/sh",
            "-lc",
        ),
    };
    format!(
        r#"#!/bin/sh
# Managed by Cursor-BYOK-Next. Launches Cursor with the active local proxy env.
set -eu

DATA_DIR={quoted_data}
STATE_FILE="$DATA_DIR/harness.json"
CA_CERT="$DATA_DIR/ca/ca.crt"
CURSOR_BIN={quoted_exe}

{fallback_search}

PORT=""
if [ -f "$STATE_FILE" ]; then
  PORT="$(sed -n 's/.*"proxyPort"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' "$STATE_FILE" | head -n 1)"
fi

USER_SHELL="${{SHELL:-{default_shell}}}"
if [ -n "$PORT" ] && [ "$PORT" -gt 0 ] 2>/dev/null; then
  PROXY="http://127.0.0.1:$PORT"
  exec "$USER_SHELL" {shell_flags} '
    export HTTPS_PROXY="$1" HTTP_PROXY="$1" https_proxy="$1" http_proxy="$1"
    export NODE_USE_SYSTEM_CA=1 NODE_EXTRA_CA_CERTS="$2"
    unset ALL_PROXY all_proxy NO_PROXY no_proxy
    export TERM="${{TERM:-xterm-256color}}"
    bin="$3"
    shift 3
    exec "$bin" "$@"
  ' _ "$PROXY" "$CA_CERT" "$CURSOR_BIN" "$@"
fi

exec "$CURSOR_BIN" "$@"
"#
    )
}

#[cfg(any(test, target_os = "linux"))]
fn install_linux_shortcut(
    desktop_file: &Path,
    launcher_script: &Path,
    data_dir: &Path,
    cursor_exe: &Path,
) -> Result<()> {
    if let Some(parent) = launcher_script.parent() {
        fs::create_dir_all(parent)?;
    }
    let script = render_posix_cursor_launcher(data_dir, cursor_exe, PosixPlatform::Linux);
    crate::storage::write(launcher_script, script.as_bytes())?;
    set_executable(launcher_script)?;

    if let Some(parent) = desktop_file.parent() {
        fs::create_dir_all(parent)?;
    }
    let desktop = render_linux_desktop_entry(launcher_script);
    crate::storage::write(desktop_file, desktop.as_bytes())?;
    Ok(())
}

#[cfg(any(test, target_os = "linux"))]
fn render_linux_desktop_entry(launcher_script: &Path) -> String {
    let exec_path = desktop_exec_quote(&launcher_script.display().to_string());
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Grok Build BYOK\n\
         Comment=Launch Grok Build BYOK with the Cursor-BYOK-Next local proxy\n\
         Exec={exec_path} %F\n\
         Icon=cursor\n\
         Terminal=false\n\
         Categories=Development;IDE;\n\
         StartupNotify=true\n"
    )
}

#[cfg(any(test, target_os = "linux"))]
fn desktop_exec_quote(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

#[cfg(any(test, target_os = "windows"))]
fn install_windows_shortcut(
    lnk_path: &Path,
    vbs_path: &Path,
    data_dir: &Path,
    cursor_exe: &Path,
) -> Result<()> {
    if let Some(parent) = vbs_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let vbs = render_windows_vbs_launcher(data_dir, cursor_exe);
    crate::storage::write(vbs_path, vbs.as_bytes())?;

    if let Some(parent) = lnk_path.parent() {
        fs::create_dir_all(parent)?;
    }
    #[cfg(target_os = "windows")]
    {
        create_windows_lnk(lnk_path, vbs_path, cursor_exe)?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        crate::storage::write(lnk_path, b"test-lnk")?;
    }
    Ok(())
}

#[cfg(any(test, target_os = "windows"))]
fn render_windows_vbs_launcher(data_dir: &Path, cursor_exe: &Path) -> String {
    let data = vbs_escape(&data_dir.display().to_string());
    let exe = vbs_escape(&cursor_exe.display().to_string());
    format!(
        "' Managed by Cursor-BYOK-Next. Launches Cursor with the active local proxy env.\r\n\
         Option Explicit\r\n\
         Dim shell, fso, dataDir, stateFile, caCert, cursorExe, env, port, raw, re, matches, args, i\r\n\
         Set shell = CreateObject(\"WScript.Shell\")\r\n\
         Set fso = CreateObject(\"Scripting.FileSystemObject\")\r\n\
         dataDir = \"{data}\"\r\n\
         stateFile = dataDir & \"\\harness.json\"\r\n\
         caCert = dataDir & \"\\ca\\ca.crt\"\r\n\
         cursorExe = \"{exe}\"\r\n\
         If Not fso.FileExists(cursorExe) Then\r\n\
           cursorExe = shell.ExpandEnvironmentStrings(\"%LOCALAPPDATA%\\Programs\\cursor\\Cursor.exe\")\r\n\
         End If\r\n\
         port = \"\"\r\n\
         If fso.FileExists(stateFile) Then\r\n\
           raw = fso.OpenTextFile(stateFile, 1).ReadAll\r\n\
           Set re = New RegExp\r\n\
           re.Pattern = \"\"\"proxyPort\"\"\\s*:\\s*([0-9]+)\"\r\n\
           Set matches = re.Execute(raw)\r\n\
           If matches.Count > 0 Then\r\n\
             port = matches(0).SubMatches(0)\r\n\
           End If\r\n\
         End If\r\n\
         If port <> \"\" And port <> \"0\" Then\r\n\
           Set env = shell.Environment(\"Process\")\r\n\
           env(\"HTTPS_PROXY\") = \"http://127.0.0.1:\" & port\r\n\
           env(\"HTTP_PROXY\") = \"http://127.0.0.1:\" & port\r\n\
           env(\"https_proxy\") = \"http://127.0.0.1:\" & port\r\n\
           env(\"http_proxy\") = \"http://127.0.0.1:\" & port\r\n\
           env(\"NODE_USE_SYSTEM_CA\") = \"1\"\r\n\
           env(\"NODE_EXTRA_CA_CERTS\") = caCert\r\n\
           env.Remove \"ALL_PROXY\"\r\n\
           env.Remove \"all_proxy\"\r\n\
           env.Remove \"NO_PROXY\"\r\n\
           env.Remove \"no_proxy\"\r\n\
         End If\r\n\
         args = \"\"\r\n\
         For i = 0 To WScript.Arguments.Count - 1\r\n\
           args = args & \" \"\"\" & Replace(WScript.Arguments(i), \"\"\"\", \"\"\"\"\"\") & \"\"\"\"\r\n\
         Next\r\n\
         shell.Run \"\"\"\" & cursorExe & \"\"\"\" & args, 1, False\r\n"
    )
}

#[cfg(any(test, target_os = "windows"))]
fn vbs_escape(value: &str) -> String {
    value.replace('"', "\"\"")
}

#[cfg(target_os = "windows")]
fn create_windows_lnk(lnk_path: &Path, vbs_path: &Path, cursor_exe: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt as _;

    let lnk = ps_single_quote(&lnk_path.display().to_string());
    let vbs = ps_single_quote(&vbs_path.display().to_string());
    let icon = ps_single_quote(&format!("{},0", cursor_exe.display()));
    let script = format!(
        "$s = (New-Object -ComObject WScript.Shell).CreateShortcut({lnk}); \
         $s.TargetPath = 'wscript.exe'; \
         $s.Arguments = '//B \"' + {vbs} + '\"'; \
         $s.IconLocation = {icon}; \
         $s.Description = 'Launch Cursor with Cursor-BYOK-Next local proxy'; \
         $s.Save()"
    );
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| Error::Process(format!("could not create Windows shortcut: {error}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(Error::Process(format!(
            "could not create Windows shortcut: {stderr}"
        )));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn ps_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(any(test, target_os = "macos", target_os = "linux"))]
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms)?;
    Ok(())
}

#[cfg(all(not(unix), test))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "Unix builds chmod launcher scripts to 0755 and can fail"
)]
fn set_executable(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(any(test, target_os = "macos"))]
fn remove_dir_if_exists(path: &Path) -> Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(any(test, target_os = "windows", target_os = "linux"))]
fn remove_file_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_molten_daemon_pid_file_format() {
        assert_eq!(
            parse_daemon_pid("75615 Fri Dec 11 06:50:24 2026\n"),
            Some(75615)
        );
        assert_eq!(parse_daemon_pid("42"), Some(42));
        assert_eq!(parse_daemon_pid("0 Fri Dec 11"), None);
        assert_eq!(parse_daemon_pid("not-a-pid"), None);
        assert_eq!(parse_daemon_pid("   \n"), None);
    }

    #[test]
    fn classifies_glass_health_states() {
        assert_eq!(
            classify_health(
                GlassProbe {
                    proxy_running: false,
                    launched_with_proxy: true,
                    last_seen_ms: Some(123),
                },
                Some(42),
            ),
            GlassHealth::Disabled
        );
        assert_eq!(
            classify_health(
                GlassProbe {
                    proxy_running: true,
                    launched_with_proxy: false,
                    last_seen_ms: Some(123),
                },
                Some(42),
            ),
            GlassHealth::Proxied
        );
        assert_eq!(
            classify_health(
                GlassProbe {
                    proxy_running: true,
                    launched_with_proxy: true,
                    last_seen_ms: None,
                },
                Some(42),
            ),
            GlassHealth::Ready
        );
        assert_eq!(
            classify_health(
                GlassProbe {
                    proxy_running: true,
                    launched_with_proxy: false,
                    last_seen_ms: None,
                },
                None,
            ),
            GlassHealth::Ready
        );
        assert_eq!(
            classify_health(
                GlassProbe {
                    proxy_running: true,
                    launched_with_proxy: false,
                    last_seen_ms: None,
                },
                Some(42),
            ),
            GlassHealth::Untracked
        );
    }

    #[test]
    fn extracts_nul_delimited_login_shell_env_ignoring_banners() {
        let mut raw = Vec::new();
        raw.extend_from_slice(b"Welcome to zsh!\n");
        raw.extend_from_slice(ENV_START_MARKER.as_bytes());
        raw.extend_from_slice(b"PATH=/opt/homebrew/bin:/usr/bin\0");
        raw.extend_from_slice(b"HTTPS_PROXY=http://127.0.0.1:7890\0");
        raw.extend_from_slice(b"MULTILINE=line1\nline2\0");
        raw.extend_from_slice(b"EMPTY=\0");
        raw.extend_from_slice(ENV_END_MARKER.as_bytes());
        raw.extend_from_slice(b"bye\n");

        let env = extract_nul_env(&raw).unwrap();
        assert_eq!(
            env.get("PATH").map(String::as_str),
            Some("/opt/homebrew/bin:/usr/bin")
        );
        assert_eq!(
            env.get("HTTPS_PROXY").map(String::as_str),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            env.get("MULTILINE").map(String::as_str),
            Some("line1\nline2")
        );
        assert_eq!(env.get("EMPTY").map(String::as_str), Some(""));
    }

    #[test]
    fn force_overrides_proxy_and_sets_term_without_losing_path() {
        let mut env = BTreeMap::from([
            ("PATH".to_owned(), "/opt/homebrew/bin:/usr/bin".to_owned()),
            ("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned()),
            ("https_proxy".to_owned(), "http://127.0.0.1:7890".to_owned()),
            ("ALL_PROXY".to_owned(), "socks5://127.0.0.1:7890".to_owned()),
            ("NO_PROXY".to_owned(), "api2.cursor.sh".to_owned()),
        ]);

        apply_proxy_overrides(
            &mut env,
            "http://127.0.0.1:39831",
            Path::new("/tmp/ca.crt"),
            TermPolicy::EnsureNonEmpty,
        );

        assert_eq!(
            env.get("PATH").map(String::as_str),
            Some("/opt/homebrew/bin:/usr/bin")
        );
        for key in [HTTPS_PROXY, HTTP_PROXY, HTTPS_PROXY_LOWER, HTTP_PROXY_LOWER] {
            assert_eq!(
                env.get(key).map(String::as_str),
                Some("http://127.0.0.1:39831")
            );
        }
        assert_eq!(env.get(NODE_USE_SYSTEM_CA).map(String::as_str), Some("1"));
        assert_eq!(
            env.get(NODE_EXTRA_CA_CERTS).map(String::as_str),
            Some("/tmp/ca.crt")
        );
        assert_eq!(env.get(TERM_VAR).map(String::as_str), Some(DEFAULT_TERM));
        assert!(!env.contains_key(ALL_PROXY));
        assert!(!env.contains_key(NO_PROXY));

        let mut win_env = BTreeMap::new();
        apply_proxy_overrides(
            &mut win_env,
            "http://127.0.0.1:39831",
            Path::new("C:\\ca.crt"),
            TermPolicy::LeaveUnchanged,
        );
        assert!(!win_env.contains_key(TERM_VAR));
    }

    #[test]
    fn installs_and_removes_shortcut_in_temp_directory() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let shortcut_root = dir.path().join("shortcuts");
        let fake_cursor = dir.path().join("Cursor.app/Contents/MacOS/Cursor");
        fs::create_dir_all(fake_cursor.parent().unwrap()).unwrap();
        fs::write(&fake_cursor, b"#!/bin/sh\n").unwrap();

        let store = GlassStore::at(
            data_dir,
            dir.path().join("molten-daemon.pid"),
            &shortcut_root,
            Some(fake_cursor),
        );

        let initial = store.status(GlassProbe {
            proxy_running: false,
            launched_with_proxy: false,
            last_seen_ms: None,
        });
        assert!(initial.cursor_installed);
        assert!(initial.shortcut_supported);
        assert!(!initial.shortcut_installed);

        store
            .set_shortcut_installed(TakeoverIntent::Enabled)
            .unwrap();
        let installed = store.status(GlassProbe {
            proxy_running: true,
            launched_with_proxy: true,
            last_seen_ms: None,
        });
        assert!(installed.shortcut_installed);
        assert_eq!(installed.health, GlassHealth::Ready);

        store
            .set_shortcut_installed(TakeoverIntent::Disabled)
            .unwrap();
        let removed = store.status(GlassProbe {
            proxy_running: true,
            launched_with_proxy: false,
            last_seen_ms: None,
        });
        assert!(!removed.shortcut_installed);
    }

    #[test]
    fn probe_reports_live_current_process_pid() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("molten-daemon.pid");
        let me = std::process::id();
        fs::write(&pid_file, format!("{me} Fri Dec 11 06:50:24 2026\n")).unwrap();

        let store = GlassStore::at(
            dir.path().join("data"),
            pid_file,
            &dir.path().join("shortcuts"),
            None,
        );
        let status = store.status(GlassProbe {
            proxy_running: true,
            launched_with_proxy: false,
            last_seen_ms: None,
        });
        assert!(status.daemon_running);
        assert_eq!(status.daemon_pid, Some(me));
        assert_eq!(status.health, GlassHealth::Untracked);
    }

    #[test]
    fn renders_all_platform_shortcuts_with_dynamic_harness_port_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let fake_cursor = dir.path().join("Cursor");
        fs::write(&fake_cursor, b"stub").unwrap();

        let mac_store = GlassStore {
            data_dir: data_dir.clone(),
            daemon_pid_file: dir.path().join("pid"),
            shortcut: ShortcutTarget::MacosApp(dir.path().join("mac/Grok Build BYOK.app")),
            cursor_override: Some(fake_cursor.clone()),
        };
        mac_store
            .set_shortcut_installed(TakeoverIntent::Enabled)
            .unwrap();
        let mac_launcher = fs::read_to_string(
            dir.path()
                .join("mac/Grok Build BYOK.app/Contents/MacOS/cursor-byok-launcher"),
        )
        .unwrap();
        assert!(mac_launcher.contains("harness.json"));
        assert!(mac_launcher.contains("HTTPS_PROXY"));
        assert!(mac_launcher.contains("NODE_EXTRA_CA_CERTS"));
        mac_store
            .set_shortcut_installed(TakeoverIntent::Disabled)
            .unwrap();
        assert!(!dir.path().join("mac/Grok Build BYOK.app").exists());

        let win_store = GlassStore {
            data_dir: data_dir.clone(),
            daemon_pid_file: dir.path().join("pid"),
            shortcut: ShortcutTarget::WindowsDesktop {
                lnk_path: dir.path().join("win/Grok Build BYOK.lnk"),
                vbs_path: dir.path().join("win/cursor-byok.vbs"),
            },
            cursor_override: Some(fake_cursor.clone()),
        };
        win_store
            .set_shortcut_installed(TakeoverIntent::Enabled)
            .unwrap();
        let vbs = fs::read_to_string(dir.path().join("win/cursor-byok.vbs")).unwrap();
        assert!(vbs.contains("harness.json"));
        assert!(vbs.contains("HTTPS_PROXY"));
        assert!(vbs.contains("NODE_EXTRA_CA_CERTS"));
        win_store
            .set_shortcut_installed(TakeoverIntent::Disabled)
            .unwrap();
        assert!(!dir.path().join("win/cursor-byok.vbs").exists());

        let linux_store = GlassStore {
            data_dir,
            daemon_pid_file: dir.path().join("pid"),
            shortcut: ShortcutTarget::LinuxDesktop {
                desktop_file: dir.path().join("linux/grok-build-byok.desktop"),
                launcher_script: dir.path().join("linux/cursor-byok"),
            },
            cursor_override: Some(fake_cursor),
        };
        linux_store
            .set_shortcut_installed(TakeoverIntent::Enabled)
            .unwrap();
        let desktop = fs::read_to_string(dir.path().join("linux/grok-build-byok.desktop")).unwrap();
        assert!(desktop.contains("Name=Grok Build BYOK"));
        assert!(desktop.contains("cursor-byok"));
        linux_store
            .set_shortcut_installed(TakeoverIntent::Disabled)
            .unwrap();
        assert!(!dir.path().join("linux/grok-build-byok.desktop").exists());
    }
}
