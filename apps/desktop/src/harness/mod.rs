//! Makes Cursor route its own traffic to this app.
//!
//! Takeover needs three things at once, and each failure has a different
//! symptom:
//!
//! | What | Who writes it | Without it |
//! |---|---|---|
//! | Cursor points at the local proxy | [`SettingsStore`] | Cursor talks to `api2.cursor.sh` directly |
//! | Cursor trusts the certificates the proxy signs | [`CaManager`] | every `*.cursor.sh` request fails TLS |
//! | Cursor believes it is signed in | [`AccountStore`] | sign-in and quota UI breaks |
//!
//! `process` quits Cursor and Glass's daemon, and `glass` relaunches Cursor
//! with proxy environment variables scoped solely to Cursor's process tree
//! (never mutating the global GUI session). This module is the state machine
//! over the whole lifecycle, and every entry point is safe to call twice.

mod account;
mod ca;
mod glass;
mod grok_cli;
mod process;
mod proxy;
mod settings;
mod state;

#[cfg(any(test, target_os = "windows"))]
mod windows;

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use parking_lot::{Mutex as SyncMutex, RwLock};
use serde::Serialize;
use tokio::sync::Mutex;

use crate::storage::{FileLock, LockHolder, LockOutcome, describe_holder};

use self::{
    account::AccountStore,
    ca::{CaManager, LoadedCa},
    glass::{GlassProbe, GlassStore},
    grok_cli::GrokCliStore,
    proxy::{ProxyRuntime, Routing},
    settings::{ManagedSettings, SettingsStore},
    state::{HarnessState, HarnessStateStore, PortChoice},
};

pub use self::account::request_uses_local_cursor_token;
pub use self::glass::{GlassHealth, GlassStatus};
pub use self::grok_cli::{
    GrokCliSettings, GrokCliStatus, GrokSideCallModels, subscribe_grok_side_call_models,
};
pub use self::process::terminate_cursor as quit_cursor;
#[cfg(feature = "cursor-capture")]
pub use self::proxy::{ProxyCapture, ROUTE_HEADER};
pub use self::proxy::{RequestHead, Routing as ProxyRouting, UPSTREAM_URL_HEADER, is_cursor_host};

/// Errors from copying Cursor's files and from running the proxy.
///
/// `Config` and `Process` carry their own description because they report
/// violated invariants of this app ("the CA is not trusted", "Cursor is not
/// running") rather than a wrapped foreign error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Config(String),
    #[error("{0}")]
    Process(String),
    #[error("{0}")]
    Proxy(String),
    #[error("cannot read Cursor's account database: {source}")]
    Database {
        #[source]
        source: sqlx::Error,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl From<sqlx::Error> for Error {
    fn from(source: sqlx::Error) -> Self {
        Self::Database { source }
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Whether the system trusts the CA this app generated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaState {
    /// No CA yet.
    Missing,
    /// Generated, but not installed into the system's trust store.
    Untrusted,
    /// Trusted: takeover may start.
    Ready,
    /// The pair is incomplete, mismatched or expired.
    Invalid,
}

/// What the user asked takeover to do.
///
/// A switch at the TSX boundary is a boolean; this is the same two states with
/// a name the state machine can read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeoverIntent {
    Enabled,
    Disabled,
}

impl TakeoverIntent {
    #[must_use]
    fn is_enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

impl From<bool> for TakeoverIntent {
    fn from(enabled: bool) -> Self {
        if enabled {
            Self::Enabled
        } else {
            Self::Disabled
        }
    }
}

/// How much of takeover is actually working right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationState {
    Disabled,
    Enabled,
    /// The proxy and the settings disagree: one of them is stale.
    Degraded,
}

/// What a settings dialog shows. `proxyUrl` is present only while the proxy
/// runs, so the UI can tell "off" from "starting" from "failed".
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessStatus {
    pub platform: String,
    pub ca: CaState,
    pub integration: IntegrationState,
    pub settings_applied: bool,
    pub proxy_url: Option<String>,
    pub proxy_port: Option<u16>,
    /// The port the user chose in system settings. `0` asks the OS to pick;
    /// absent means no choice was saved, so the last bound port is reused.
    pub preferred_proxy_port: Option<u16>,
    /// Cursor Glass daemon proxy readiness, liveness, and shortcut state.
    pub glass: GlassStatus,
    /// Where this app keeps `harness.json`, the CA, providers and settings.
    pub data_dir: String,
    pub ca_install_command: Option<String>,
    /// Native `grok` / `cursor-agent` CLI shell wrapper state.
    pub grok_cli: GrokCliStatus,
}

/// Where takeover writes. Tests build one of these pointing at temporary files.
#[derive(Debug)]
pub struct HarnessPaths {
    pub settings: SettingsStore,
    pub account: AccountStore,
    pub ca: CaManager,
    pub state: HarnessStateStore,
    pub glass: GlassStore,
    pub grok_cli: GrokCliStore,
    /// The app's own directory, shown in system settings.
    pub data_dir: PathBuf,
    takeover_lock: PathBuf,
    allow_auto_restore: bool,
    /// When false, enable/disable never quit or launch real Cursor processes.
    /// Tests leave this off so they cannot touch a live Cursor session.
    live_cursor_session: bool,
}

impl HarnessPaths {
    /// Cursor's real files, and this app's own data directory.
    ///
    /// # Errors
    ///
    /// Fails when the home directory cannot be resolved or `~/.cursor-byok-next`
    /// cannot be created.
    pub fn managed() -> Result<Self> {
        let data_dir = crate::storage::data_dir()?;
        Ok(Self {
            settings: SettingsStore::managed()?,
            account: AccountStore::managed()?,
            ca: CaManager::at(data_dir.join("ca")),
            state: HarnessStateStore::at(data_dir.join("harness.json")),
            glass: GlassStore::managed(data_dir.clone())?,
            grok_cli: GrokCliStore::managed(data_dir.clone())?,
            data_dir,
            takeover_lock: crate::storage::takeover_lock_path(),
            allow_auto_restore: !crate::storage::data_dir_contended(),
            live_cursor_session: true,
        })
    }
}

/// The takeover lifecycle. One per app, driven by the settings UI.
pub struct CursorHarness {
    paths: Arc<HarnessPaths>,
    ca_initialization: SyncMutex<()>,
    /// Serializes enable, disable and restoration across the proxy lock's
    /// intentional await gaps. Cursor's files are one shared state machine.
    operation: Mutex<()>,
    takeover_lease: Mutex<Option<FileLock>>,
    routing: Routing,
    proxy: Mutex<ProxyRuntime>,
    /// Whether this app launched Cursor with scoped proxy environment variables
    /// during the current takeover session.
    glass_launched_with_proxy: AtomicBool,
    /// Whether the user wants takeover, and the port last bound. Mirrors
    /// `harness.json` so the proxy can be restarted on the same port.
    intent: RwLock<HarnessState>,
    #[cfg(feature = "cursor-capture")]
    capture: Option<ProxyCapture>,
}

impl std::fmt::Debug for CursorHarness {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CursorHarness")
            .field("paths", &self.paths)
            .finish_non_exhaustive()
    }
}

/// The port takeover falls back to on platforms where it has never bound one.
/// `0` lets the OS pick; the bound port is remembered from then on.
#[cfg(target_os = "windows")]
const DEFAULT_PROXY_PORT: u16 = 39831;
#[cfg(not(target_os = "windows"))]
const DEFAULT_PROXY_PORT: u16 = 0;

impl CursorHarness {
    /// Restores the previous run's intent and port, if any.
    pub fn new(paths: HarnessPaths) -> Self {
        let intent = paths.state.load();
        Self {
            paths: Arc::new(paths),
            ca_initialization: SyncMutex::new(()),
            operation: Mutex::new(()),
            takeover_lease: Mutex::new(None),
            routing: Routing::default(),
            proxy: Mutex::new(ProxyRuntime::default()),
            glass_launched_with_proxy: AtomicBool::new(false),
            intent: RwLock::new(intent),
            #[cfg(feature = "cursor-capture")]
            capture: None,
        }
    }

    /// Restores the previous run's intent and attaches MITM traffic capture.
    #[cfg(feature = "cursor-capture")]
    #[must_use]
    pub fn with_capture(paths: HarnessPaths, capture: ProxyCapture) -> Self {
        let mut harness = Self::new(paths);
        capture.enabled.store(
            harness.intent.read().capture_enabled,
            std::sync::atomic::Ordering::Relaxed,
        );
        harness.capture = Some(capture);
        harness
    }

    /// Connects a loopback local service. If takeover is already running, this
    /// also applies its account and settings before local routing begins.
    pub async fn set_backend_addr(
        &self,
        addr: SocketAddr,
        provides: fn(&RequestHead<'_>) -> bool,
    ) -> Result<()> {
        if !addr.ip().is_loopback() {
            return Err(Error::Config(
                "the Cursor backend must be on loopback".into(),
            ));
        }
        let _operation = self.operation.lock().await;
        let url = self.proxy.lock().await.url();
        self.routing.set_backend_addr(addr, provides);
        // Starting local routing while takeover runs applies the account and
        // settings a fresh enable would, so the two paths cannot drift.
        match url {
            Some(url) => self.apply(&url).await,
            None => Ok(()),
        }
    }

    pub async fn proxy_port(&self) -> Option<u16> {
        self.proxy.lock().await.port()
    }

    /// Drops the proxy a previous, crashed run left in `settings.json`.
    /// Returns `true` when it did. A running harness is never stale.
    pub async fn cleanup_stale_settings(&self) -> Result<bool> {
        let _operation = self.operation.lock().await;
        if self.proxy.lock().await.running() {
            return Ok(false);
        }
        if self.foreign_takeover_holder().await.is_some() {
            return Ok(false);
        }
        let Some(url) = self.saved_proxy_url() else {
            return Ok(false);
        };
        if is_loopback_proxy_listening(&url).await {
            return Ok(false);
        }
        let cleared = self.clear_proxy_settings(&url).await?;
        Ok(cleared)
    }

    /// Generates the CA when missing. Blocking work: run it from a task.
    pub fn initialize_ca(&self) -> Result<()> {
        let _guard = self.ca_initialization.lock();
        self.paths.ca.initialize()
    }

    /// The current state, restoring a wanted takeover whose proxy is gone.
    ///
    /// A failed restore is logged, not returned: the screen still needs to show
    /// `degraded` and the reason the proxy is missing, rather than an error
    /// page.
    pub async fn status(&self) -> HarnessStatus {
        let _operation = self.operation.lock().await;
        self.restore().await;
        self.report().await
    }

    /// Turns takeover on or off. Enabling fails before touching Cursor when the
    /// CA is not trusted. The persisted intent is committed before files change.
    ///
    /// # Errors
    ///
    /// Fails when the intent cannot be saved, the CA is missing or untrusted,
    /// or Cursor's settings cannot be written. A failed enable leaves the
    /// persisted intent at `Enabled`, so the next status call retries it.
    pub async fn set_takeover(&self, intent: TakeoverIntent) -> Result<HarnessStatus> {
        let _operation = self.operation.lock().await;
        if intent.is_enabled() && !self.proxy.lock().await.running() {
            if let Some(holder) = self.foreign_takeover_holder().await {
                return Err(conflict_error(holder.as_ref(), None));
            }
            if let Some(live_url) = self.live_foreign_managed_proxy().await {
                return Err(conflict_error(None, Some(&live_url)));
            }
        }
        self.update_intent(|state| state.enabled = intent.is_enabled())
            .await?;

        match intent {
            TakeoverIntent::Enabled => self.enable().await?,
            TakeoverIntent::Disabled => self.disable().await?,
        }
        Ok(self.report().await)
    }

    /// Remembers the port the user asked for; `Some(0)` lets the OS pick and
    /// `None` clears the choice. Takes effect the next time the proxy starts.
    ///
    /// # Errors
    ///
    /// Fails when `harness.json` cannot be written; the in-memory intent then
    /// keeps its previous value.
    pub async fn set_preferred_port(&self, port: Option<u16>) -> Result<HarnessStatus> {
        let _operation = self.operation.lock().await;
        self.update_intent(|intent| intent.preferred_port = PortChoice::from_boundary(port))
            .await?;
        Ok(self.report().await)
    }

    /// Restarts (or starts) Cursor with proxy and CA environment variables
    /// scoped solely to Cursor's process tree so Glass's `grok-agents` daemon
    /// routes through the active local proxy without touching global session env.
    ///
    /// # Errors
    ///
    /// Fails when takeover is not currently active or Cursor cannot be located
    /// or spawned.
    pub async fn launch_cursor(&self) -> Result<HarnessStatus> {
        let _operation = self.operation.lock().await;
        let Some(url) = self.proxy.lock().await.url() else {
            return Err(Error::Config(
                "enable Cursor takeover before launching Cursor with the local proxy".into(),
            ));
        };
        let preferred_exe = if self.paths.live_cursor_session {
            match process::terminate_cursor_for_relaunch().await {
                Ok(outcome) => outcome.executable,
                Err(error) => {
                    tracing::warn!(%error, "could not quit Cursor before scoped launch");
                    None
                }
            }
        } else {
            None
        };
        self.routing.clear_glass_traffic();
        if self.paths.live_cursor_session {
            let paths = Arc::clone(&self.paths);
            let proxy_url = url.clone();
            blocking("the scoped Cursor launch task failed", move || {
                paths
                    .glass
                    .launch_cursor(&proxy_url, preferred_exe.as_deref())
            })
            .await?;
        }
        self.glass_launched_with_proxy
            .store(true, Ordering::Relaxed);
        Ok(self.report().await)
    }

    /// Installs or removes the desktop / Dock shortcut that launches Cursor
    /// with the active local proxy env read dynamically from `harness.json`.
    pub async fn set_glass_shortcut(&self, intent: TakeoverIntent) -> Result<HarnessStatus> {
        let _operation = self.operation.lock().await;
        let paths = Arc::clone(&self.paths);
        blocking("the Cursor shortcut installation task failed", move || {
            paths.glass.set_shortcut_installed(intent)
        })
        .await?;
        Ok(self.report().await)
    }

    /// Whether outbound Cursor API traffic should be recorded.
    #[cfg(feature = "cursor-capture")]
    #[must_use]
    pub fn capture_enabled(&self) -> bool {
        self.intent.read().capture_enabled
    }

    /// Remembers the capture switch and returns the new value. The caller is
    /// responsible for updating the running proxy's atomic flag.
    ///
    /// # Errors
    ///
    /// Fails when `harness.json` cannot be written; the in-memory intent then
    /// keeps its previous value.
    #[cfg(feature = "cursor-capture")]
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the switch maps 1:1 to a stored boolean; an enum would only move the translation"
    )]
    pub async fn set_capture_enabled(&self, enabled: bool) -> Result<bool> {
        let _operation = self.operation.lock().await;
        self.update_intent(|intent| intent.capture_enabled = enabled)
            .await?;
        let current = self.intent.read().capture_enabled;
        if let Some(capture) = &self.capture {
            capture
                .enabled
                .store(current, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(current)
    }

    /// Installs or removes the managed shell wrapper for the native `grok` CLI.
    pub async fn set_grok_cli(&self, intent: TakeoverIntent) -> Result<HarnessStatus> {
        let _operation = self.operation.lock().await;
        let paths = Arc::clone(&self.paths);
        blocking("the grok CLI integration task failed", move || {
            paths.grok_cli.set_installed(intent)
        })
        .await?;
        Ok(self.report().await)
    }

    /// Saves the auxiliary call settings for the managed `grokk` CLI launcher
    /// and refreshes the installed launcher script when present.
    pub async fn set_grok_cli_settings(&self, settings: GrokCliSettings) -> Result<HarnessStatus> {
        let _operation = self.operation.lock().await;
        let paths = Arc::clone(&self.paths);
        blocking("the grok CLI settings task failed", move || {
            paths.grok_cli.set_settings(settings)
        })
        .await?;
        Ok(self.report().await)
    }

    /// The one read-modify-write of the intent. Callers hold `operation`.
    async fn update_intent(&self, change: impl FnOnce(&mut HarnessState)) -> Result<()> {
        let mut intent = *self.intent.read();
        change(&mut intent);
        self.save_intent(intent).await?;
        *self.intent.write() = intent;
        Ok(())
    }

    /// Restores a wanted takeover without propagating recovery errors to the
    /// status screen. `report` exposes the resulting degraded state instead.
    async fn restore(&self) {
        if !self.paths.allow_auto_restore {
            tracing::warn!(
                "skipping Cursor takeover auto-restore because another instance owns this data directory"
            );
            return;
        }
        if !self.intent.read().enabled || self.ca_state().await != CaState::Ready {
            return;
        }
        let proxy_url = {
            let proxy = self.proxy.lock().await;
            proxy.running().then(|| proxy.url()).flatten()
        };
        if proxy_url.is_none() {
            if let Some(holder) = self.foreign_takeover_holder().await {
                tracing::info!(
                    holder = %describe_holder(holder.as_ref()),
                    "skipping Cursor takeover auto-restore while another instance holds takeover"
                );
                return;
            }
            if let Some(live_url) = self.live_foreign_managed_proxy().await {
                tracing::info!(
                    proxy_url = %live_url,
                    "skipping Cursor takeover auto-restore while another live proxy is active"
                );
                return;
            }
        }
        let healthy = match proxy_url.as_deref() {
            Some(url) => self
                .managed_settings(Some(url))
                .await
                .is_ok_and(ManagedSettings::is_applied),
            None => false,
        };
        if !healthy && let Err(error) = self.enable().await {
            tracing::warn!(%error, "could not restore Cursor takeover");
        }
    }

    /// Probes independently, so one unreadable file cannot hide the rest of
    /// the integration state. An inconsistent or unreadable state is degraded.
    async fn report(&self) -> HarnessStatus {
        let ca = self.ca_state().await;
        // Snapshot the proxy under its lock, then drop it before touching the
        // filesystem: `managed_state` reads and parses `settings.json`.
        let (proxy_url, proxy_port, proxy_running) = {
            let proxy = self.proxy.lock().await;
            (proxy.url(), proxy.port(), proxy.running())
        };
        let foreign_owner = !proxy_running && self.foreign_takeover_holder().await.is_some();
        let (settings_applied, integration) = if foreign_owner {
            (false, IntegrationState::Disabled)
        } else {
            let settings_url = proxy_url.clone().or_else(|| self.saved_proxy_url());
            let settings = self
                .managed_settings(settings_url.as_deref())
                .await
                .inspect_err(|error| tracing::warn!(%error, "could not read Cursor settings"));
            let settings_applied = settings.as_ref().is_ok_and(|state| state.is_applied());
            let integration = match (proxy_running, settings_applied, settings) {
                (false, false, Ok(ManagedSettings::NotConfigured | ManagedSettings::Missing)) => {
                    IntegrationState::Disabled
                }
                (true, true, _) => IntegrationState::Enabled,
                _ => IntegrationState::Degraded,
            };
            (settings_applied, integration)
        };
        let glass = self.glass_status(proxy_url.as_deref()).await;
        let grok_cli = self.grok_cli_status(proxy_url.as_deref()).await;
        HarnessStatus {
            platform: std::env::consts::OS.to_owned(),
            ca,
            integration,
            settings_applied,
            proxy_port,
            proxy_url,
            preferred_proxy_port: self.intent.read().preferred_port.as_boundary(),
            glass,
            data_dir: self.paths.data_dir.display().to_string(),
            ca_install_command: self.paths.ca.install_command(),
            grok_cli,
        }
    }

    async fn glass_status(&self, proxy_url: Option<&str>) -> GlassStatus {
        let probe = GlassProbe {
            proxy_running: proxy_url.is_some(),
            launched_with_proxy: self.glass_launched_with_proxy.load(Ordering::Relaxed),
            last_seen_ms: self.routing.glass_last_seen_ms(),
        };
        let paths = Arc::clone(&self.paths);
        match blocking("the Glass status probe task failed", move || {
            Ok(paths.glass.status(probe))
        })
        .await
        {
            Ok(status) => status,
            Err(error) => {
                tracing::warn!(%error, "could not inspect Cursor Glass status");
                self.paths.glass.status(probe)
            }
        }
    }

    async fn grok_cli_status(&self, proxy_url: Option<&str>) -> GrokCliStatus {
        let paths = Arc::clone(&self.paths);
        let url = proxy_url.map(str::to_owned);
        match blocking("the grok CLI inspection task failed", move || {
            Ok(paths.grok_cli.status(url.as_deref()))
        })
        .await
        {
            Ok(status) => status,
            Err(error) => {
                tracing::warn!(%error, "could not inspect grok CLI integration");
                self.paths.grok_cli.status(proxy_url)
            }
        }
    }

    /// Reads the CA state. It touches the filesystem and, on macOS, runs
    /// `security`, so it must not block the async runtime.
    async fn ca_state(&self) -> CaState {
        let paths = Arc::clone(&self.paths);
        match blocking("the CA inspection task failed", move || paths.ca.state()).await {
            Ok(state) => state,
            Err(error) => {
                tracing::warn!(%error, "could not inspect the local CA");
                CaState::Invalid
            }
        }
    }

    /// Loads the CA off the async runtime: reading and parsing the key pair is
    /// CPU and file work, and on a network filesystem it can stall.
    async fn ca_load(&self) -> Result<LoadedCa> {
        let paths = Arc::clone(&self.paths);
        blocking("the CA load task failed", move || paths.ca.load()).await
    }

    /// Reads the managed state of Cursor's `settings.json` off the async
    /// thread; the file is a synchronous read and JSONC parse.
    async fn managed_settings(&self, proxy_url: Option<&str>) -> Result<ManagedSettings> {
        let paths = Arc::clone(&self.paths);
        let proxy_url = proxy_url.map(str::to_owned);
        blocking("the settings inspection task failed", move || {
            paths.settings.managed_state(proxy_url.as_deref())
        })
        .await
    }

    /// Writes Cursor's proxy setting off the async thread; Cursor may be
    /// running, so this is a read-modify-write of a JSONC file plus a rename.
    async fn write_proxy_settings(&self, proxy_url: &str) -> Result<()> {
        let paths = Arc::clone(&self.paths);
        let proxy_url = proxy_url.to_owned();
        blocking("the settings write task failed", move || {
            paths.settings.write_proxy_settings(&proxy_url)
        })
        .await
    }

    /// Clears this app's proxy setting off the async thread. Only a managed,
    /// loopback entry is touched; anything else is left alone, and `false`
    /// reports that nothing matched.
    async fn clear_proxy_settings(&self, proxy_url: &str) -> Result<bool> {
        let paths = Arc::clone(&self.paths);
        let proxy_url = proxy_url.to_owned();
        blocking("the settings cleanup task failed", move || {
            paths.settings.clear_proxy_settings(&proxy_url)
        })
        .await
    }

    /// Writes `harness.json` off the async thread so a slow disk cannot stall
    /// the operation that holds Cursor's state machine.
    async fn save_intent(&self, intent: HarnessState) -> Result<()> {
        let paths = Arc::clone(&self.paths);
        blocking("the takeover intent save task failed", move || {
            paths.state.save(intent)
        })
        .await
    }

    fn saved_proxy_url(&self) -> Option<String> {
        self.intent
            .read()
            .proxy_port
            .map(|port| format!("http://127.0.0.1:{port}"))
    }

    async fn enable(&self) -> Result<()> {
        if self.ca_state().await != CaState::Ready {
            return Err(Error::Config(
                "trust the local CA before enabling Cursor takeover".into(),
            ));
        }
        if let LeaseCheck::Contended(holder) = self.acquire_takeover_lease().await? {
            return Err(conflict_error(holder.as_ref(), None));
        }
        let result = self.enable_with_lease().await;
        if result.is_err() && !self.proxy.lock().await.running() {
            self.release_takeover_lease().await;
        }
        result
    }

    async fn enable_with_lease(&self) -> Result<()> {
        // Read the running URL and release the proxy lock before any `.await`:
        // recycling Cursor takes a full process scan and would otherwise
        // block `status()` and `proxy_port()` behind it.
        let running_url = self.proxy.lock().await.url();
        if running_url.is_none()
            && let Some(live_url) = self.live_foreign_managed_proxy().await
        {
            return Err(conflict_error(None, Some(&live_url)));
        }
        if let Some(url) = running_url {
            self.apply(&url).await?;
            self.recycle_and_relaunch_cursor(&url).await;
            return Ok(());
        }
        // Load the CA before taking the proxy lock: reading and parsing the key
        // pair is blocking work, and the proxy lock is held across the start.
        let ca = self.ca_load().await?;
        let mut proxy = self.proxy.lock().await;
        let Some(url) = proxy.url() else {
            // Reuse the port the user chose, else the one Cursor's settings were
            // already pointed at, so a restart never invalidates them. A saved `0`
            // is the user asking for a fresh OS pick, so it is not a fallback.
            let intent = *self.intent.read();
            let preferred = intent
                .preferred_port
                .request(intent.proxy_port, DEFAULT_PROXY_PORT);
            let started = proxy
                .start(
                    self.routing.clone(),
                    ca,
                    preferred,
                    #[cfg(feature = "cursor-capture")]
                    self.capture.clone(),
                )
                .await?;
            if preferred != 0 && started.port != preferred {
                tracing::warn!(
                    requested = preferred,
                    actual_port = started.port,
                    "the preferred proxy port was taken"
                );
            }
            let url = started.url.clone();
            let port = started.port;
            // The proxy is running now; release the lock before writing files.
            drop(proxy);

            // Cursor's files and the remembered port must both name the port that
            // is actually open, or the next start leaves Cursor on a dead port. A
            // failure in either write undoes the proxy that is already listening.
            let applied = match self.apply(&url).await {
                Ok(()) => {
                    self.update_intent(|intent| intent.proxy_port = Some(port))
                        .await
                }
                Err(error) => Err(error),
            };
            if let Err(error) = applied {
                // A rollback that also fails is worth a log line: Cursor's settings
                // may still name the port that is about to close.
                if let Err(cleanup) = self.clear_proxy_settings(&url).await {
                    tracing::warn!(%cleanup, "could not roll back Cursor proxy settings");
                }
                self.proxy.lock().await.stop().await;
                return Err(error);
            }
            self.recycle_and_relaunch_cursor(&url).await;
            return Ok(());
        };
        // Another task started the proxy while this one waited for the lock.
        drop(proxy);
        self.apply(&url).await?;
        self.recycle_and_relaunch_cursor(&url).await;
        Ok(())
    }

    async fn disable(&self) -> Result<()> {
        let running_url = self.proxy.lock().await.url();
        // Glass's daemon keeps the old HTTPS_PROXY until it is recycled, even
        // after settings.json is cleared. Quit it before the listening port goes.
        self.recycle_cursor_processes().await;
        self.glass_launched_with_proxy
            .store(false, Ordering::Relaxed);
        self.routing.clear_glass_traffic();
        if let Some(url) = running_url {
            self.clear_proxy_settings(&url).await?;
            self.proxy.lock().await.stop().await;
            self.release_takeover_lease().await;
            return Ok(());
        }
        if self.foreign_takeover_holder().await.is_none()
            && let Some(url) = self.saved_proxy_url()
            && !is_loopback_proxy_listening(&url).await
        {
            self.clear_proxy_settings(&url).await?;
        }
        self.release_takeover_lease().await;
        Ok(())
    }

    async fn acquire_takeover_lease(&self) -> Result<LeaseCheck> {
        let mut lease = self.takeover_lease.lock().await;
        if lease.is_some() {
            return Ok(LeaseCheck::Acquired);
        }
        let lock_path = self.paths.takeover_lock.clone();
        let data_dir = self.paths.data_dir.clone();
        let outcome = blocking("the takeover lease lock task failed", move || {
            Ok(FileLock::try_acquire(&lock_path, Some(&data_dir))?)
        })
        .await?;
        match outcome {
            LockOutcome::Acquired(lock) => {
                *lease = Some(lock);
                Ok(LeaseCheck::Acquired)
            }
            LockOutcome::HeldByOther(holder) => Ok(LeaseCheck::Contended(holder)),
        }
    }

    async fn release_takeover_lease(&self) {
        *self.takeover_lease.lock().await = None;
    }

    async fn foreign_takeover_holder(&self) -> Option<Option<LockHolder>> {
        if self.takeover_lease.lock().await.is_some() {
            return None;
        }
        let lock_path = self.paths.takeover_lock.clone();
        let data_dir = self.paths.data_dir.clone();
        let outcome = blocking("the takeover lock probe task failed", move || {
            Ok(FileLock::try_acquire(&lock_path, Some(&data_dir))?)
        })
        .await
        .ok()?;
        match outcome {
            LockOutcome::Acquired(lock) => {
                drop(lock);
                None
            }
            LockOutcome::HeldByOther(holder) => Some(holder),
        }
    }

    async fn live_foreign_managed_proxy(&self) -> Option<String> {
        let paths = Arc::clone(&self.paths);
        let url = blocking("the managed proxy probe task failed", move || {
            paths.settings.active_managed_proxy_url()
        })
        .await
        .ok()
        .flatten()?;
        if is_loopback_proxy_listening(&url).await {
            Some(url)
        } else {
            None
        }
    }

    /// Points Cursor at a running proxy: the local account when this app serves
    /// the backend, then Cursor's `settings.json`.
    async fn apply(&self, proxy_url: &str) -> Result<()> {
        if self.routing.has_backend() {
            self.paths.account.inject_if_missing().await?;
        }
        self.write_proxy_settings(proxy_url).await?;
        Ok(())
    }

    /// Quits a running Cursor + Glass daemon and, if Cursor was running,
    /// immediately relaunches it with scoped proxy environment variables.
    /// If Cursor was not running, it is left closed so takeover does not pop
    /// open an unexpected window. Failures are logged and never block takeover.
    async fn recycle_and_relaunch_cursor(&self, proxy_url: &str) {
        if !self.paths.live_cursor_session {
            return;
        }
        let outcome = match process::terminate_cursor_for_relaunch().await {
            Ok(outcome) => outcome,
            Err(error) => {
                tracing::warn!(%error, "could not quit Cursor after applying proxy settings");
                return;
            }
        };
        if !outcome.was_running {
            return;
        }
        tracing::info!("quit Cursor so the proxy settings and scoped Glass env apply");
        self.routing.clear_glass_traffic();
        let paths = Arc::clone(&self.paths);
        let url = proxy_url.to_owned();
        let exe = outcome.executable;
        match blocking("the scoped Cursor relaunch task failed", move || {
            paths.glass.launch_cursor(&url, exe.as_deref())
        })
        .await
        {
            Ok(()) => {
                self.glass_launched_with_proxy
                    .store(true, Ordering::Relaxed);
                tracing::info!("relaunched Cursor with scoped local proxy env for Glass");
            }
            Err(error) => {
                tracing::warn!(%error, "could not relaunch Cursor with scoped proxy env");
            }
        }
    }

    /// Quits Cursor and Glass's daemon when disabling takeover.
    /// Failures are logged: this is an accelerator, never a requirement.
    async fn recycle_cursor_processes(&self) {
        if !self.paths.live_cursor_session {
            return;
        }
        match process::terminate_cursor().await {
            Ok(true) => tracing::info!("quit Cursor so proxy removal applies cleanly"),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(%error, "could not quit Cursor while disabling takeover");
            }
        }
    }
}

enum LeaseCheck {
    Acquired,
    Contended(Option<LockHolder>),
}

fn conflict_error(holder: Option<&LockHolder>, live_url: Option<&str>) -> Error {
    match live_url {
        Some(url) => Error::Config(format!(
            "Cursor takeover is already active on {url} from another instance; stop takeover there first"
        )),
        None => Error::Config(format!(
            "Cursor takeover is already held by {}; stop takeover there first",
            describe_holder(holder)
        )),
    }
}

async fn is_loopback_proxy_listening(proxy_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(proxy_url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let Some(port) = parsed.port() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    if !matches!(lower.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]") {
        return false;
    }
    let connect_host = host.trim_start_matches('[').trim_end_matches(']');
    tokio::time::timeout(
        std::time::Duration::from_millis(150),
        tokio::net::TcpStream::connect((connect_host, port)),
    )
    .await
    .is_ok_and(|result| result.is_ok())
}

/// Runs one blocking file or process operation on the blocking pool.
///
/// `context` names the operation in the error the caller sees, so a failed
/// blocking task is distinguishable from a failed file operation.
async fn blocking<T: Send + 'static>(
    context: &'static str,
    operation: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    if let Ok(current) = tokio::runtime::Handle::try_current() {
        current.spawn_blocking(operation).await.map_err(|error| {
            Error::Process(format!(
                "{context}: the blocking task did not finish: {error}"
            ))
        })?
    } else {
        operation()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[derive(Clone, Copy)]
    enum AutoRestore {
        Allowed,
        Blocked,
    }

    fn harness(dir: &tempfile::TempDir) -> CursorHarness {
        harness_with(dir, dir.path().join("takeover.lock"), AutoRestore::Allowed)
    }

    fn harness_with(
        dir: &tempfile::TempDir,
        takeover_lock: PathBuf,
        auto_restore: AutoRestore,
    ) -> CursorHarness {
        CursorHarness::new(HarnessPaths {
            settings: SettingsStore::at(dir.path().join("settings.json")),
            account: AccountStore::at(dir.path().join("state.vscdb")),
            ca: CaManager::at(dir.path().join("ca")),
            state: HarnessStateStore::at(dir.path().join("harness.json")),
            glass: GlassStore::at(
                dir.path().to_path_buf(),
                dir.path().join("molten-daemon.pid"),
                &dir.path().join("shortcuts"),
                None,
            ),
            grok_cli: GrokCliStore::at(
                dir.path().to_path_buf(),
                Some(dir.path().join(".zshrc")),
                dir.path().join("grok-config.toml"),
            ),
            data_dir: dir.path().to_path_buf(),
            takeover_lock,
            allow_auto_restore: matches!(auto_restore, AutoRestore::Allowed),
            live_cursor_session: false,
        })
    }

    #[tokio::test]
    async fn status_reports_disabled_before_anything_is_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let status = harness(&dir).status().await;

        assert_eq!(status.ca, CaState::Missing);
        assert_eq!(status.integration, IntegrationState::Disabled);
        assert!(!status.settings_applied);
        assert_eq!(status.proxy_url, None);
    }

    #[tokio::test]
    async fn enabling_without_a_trusted_ca_fails_before_touching_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let harness = harness(&dir);
        harness.initialize_ca().unwrap();

        assert!(harness.set_takeover(TakeoverIntent::Enabled).await.is_err());
        assert!(!dir.path().join("settings.json").exists());
        assert!(harness.paths.state.load().enabled);
    }

    #[test]
    fn a_boundary_switch_maps_to_an_intent() {
        assert_eq!(TakeoverIntent::from(true), TakeoverIntent::Enabled);
        assert_eq!(TakeoverIntent::from(false), TakeoverIntent::Disabled);
        assert!(TakeoverIntent::Enabled.is_enabled());
        assert!(!TakeoverIntent::Disabled.is_enabled());
    }

    #[tokio::test]
    async fn disable_clears_settings_and_persists_the_intent() {
        let dir = tempfile::tempdir().unwrap();
        let harness = harness(&dir);
        harness
            .paths
            .settings
            .write_proxy_settings("http://127.0.0.1:41000")
            .unwrap();
        *harness.intent.write() = HarnessState {
            enabled: true,
            proxy_port: Some(41000),
            preferred_port: PortChoice::Unset,
            #[cfg(feature = "cursor-capture")]
            capture_enabled: false,
        };

        harness.disable().await.unwrap();

        assert!(
            !harness
                .paths
                .settings
                .managed_state(Some("http://127.0.0.1:41000"))
                .unwrap()
                .is_applied()
        );
        assert!(!harness.paths.state.load().enabled);
    }

    #[tokio::test]
    async fn stale_cleanup_reports_whether_it_removed_anything() {
        let dir = tempfile::tempdir().unwrap();
        let harness = harness(&dir);

        assert!(!harness.cleanup_stale_settings().await.unwrap());
        harness
            .paths
            .settings
            .write_proxy_settings("http://127.0.0.1:41000")
            .unwrap();
        harness
            .paths
            .state
            .save(HarnessState {
                enabled: false,
                proxy_port: Some(41000),
                preferred_port: PortChoice::Unset,
                #[cfg(feature = "cursor-capture")]
                capture_enabled: false,
            })
            .unwrap();
        *harness.intent.write() = harness.paths.state.load();
        assert!(harness.cleanup_stale_settings().await.unwrap());
    }

    #[tokio::test]
    async fn a_stale_proxy_settings_file_is_degraded() {
        let dir = tempfile::tempdir().unwrap();
        let harness = harness(&dir);
        harness
            .paths
            .settings
            .write_proxy_settings("http://127.0.0.1:41000")
            .unwrap();
        *harness.intent.write() = HarnessState {
            enabled: false,
            proxy_port: Some(41000),
            preferred_port: PortChoice::Unset,
            #[cfg(feature = "cursor-capture")]
            capture_enabled: false,
        };

        let status = harness.status().await;
        assert_eq!(status.integration, IntegrationState::Degraded);
        assert!(status.settings_applied);
    }

    #[tokio::test]
    async fn a_chosen_port_is_remembered_for_the_next_run() {
        let dir = tempfile::tempdir().unwrap();
        let harness = harness(&dir);

        let status = harness.set_preferred_port(Some(41000)).await.unwrap();

        assert_eq!(status.preferred_proxy_port, Some(41000));
        assert_eq!(
            harness.paths.state.load().preferred_port,
            PortChoice::Fixed(std::num::NonZeroU16::new(41000).unwrap())
        );
        assert_eq!(harness.paths.state.load().proxy_port, None);
    }

    #[tokio::test]
    async fn a_saved_zero_asks_for_a_fresh_os_pick_even_after_a_bind() {
        let dir = tempfile::tempdir().unwrap();
        let harness = harness(&dir);
        *harness.intent.write() = HarnessState {
            enabled: false,
            proxy_port: Some(41000),
            preferred_port: PortChoice::Unset,
            #[cfg(feature = "cursor-capture")]
            capture_enabled: false,
        };

        let status = harness.set_preferred_port(Some(0)).await.unwrap();

        assert_eq!(status.preferred_proxy_port, Some(0));
        let intent = *harness.intent.read();
        assert_eq!(
            intent
                .preferred_port
                .request(intent.proxy_port, DEFAULT_PROXY_PORT),
            0
        );
    }

    #[test]
    fn the_port_to_bind_prefers_the_choice_over_the_last_bind() {
        let chosen = PortChoice::Fixed(std::num::NonZeroU16::new(42000).unwrap())
            .request(Some(41000), DEFAULT_PROXY_PORT);
        assert_eq!(chosen, 42000);

        let never_chosen = PortChoice::Unset.request(Some(41000), DEFAULT_PROXY_PORT);
        assert_eq!(never_chosen, 41000);

        let first_run = PortChoice::Unset.request(None, DEFAULT_PROXY_PORT);
        assert_eq!(first_run, DEFAULT_PROXY_PORT);

        let os_pick = PortChoice::OsAssigned.request(Some(41000), DEFAULT_PROXY_PORT);
        assert_eq!(os_pick, 0);
    }

    #[tokio::test]
    async fn unreadable_settings_still_return_a_degraded_status() {
        let dir = tempfile::tempdir().unwrap();
        let harness = harness(&dir);
        fs::write(dir.path().join("settings.json"), "{ not JSONC").unwrap();

        let status = harness.status().await;
        assert_eq!(status.integration, IntegrationState::Degraded);
        assert!(!status.settings_applied);
    }

    #[tokio::test]
    async fn enabling_fails_without_touching_cursor_when_another_instance_holds_takeover_lock() {
        let dir = tempfile::tempdir().unwrap();
        let lock_path = dir.path().join("shared-takeover.lock");
        let LockOutcome::Acquired(_foreign_lock) =
            FileLock::try_acquire(&lock_path, Some(dir.path())).unwrap()
        else {
            panic!("test lock acquisition must succeed");
        };
        let harness = harness_with(&dir, lock_path, AutoRestore::Allowed);
        harness.initialize_ca().unwrap();

        let err = harness
            .set_takeover(TakeoverIntent::Enabled)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("already held"), "{err}");
        assert!(!dir.path().join("settings.json").exists());
        assert!(!harness.paths.state.load().enabled);
    }

    #[tokio::test]
    async fn restore_skips_when_another_instance_holds_takeover_lock_or_auto_restore_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let lock_path = dir.path().join("shared-takeover.lock");
        let LockOutcome::Acquired(foreign_lock) =
            FileLock::try_acquire(&lock_path, Some(dir.path())).unwrap()
        else {
            panic!("test lock acquisition must succeed");
        };
        let harness = harness_with(&dir, lock_path.clone(), AutoRestore::Allowed);
        harness.initialize_ca().unwrap();
        harness
            .paths
            .state
            .save(HarnessState {
                enabled: true,
                proxy_port: Some(41000),
                preferred_port: PortChoice::Unset,
                #[cfg(feature = "cursor-capture")]
                capture_enabled: false,
            })
            .unwrap();
        *harness.intent.write() = harness.paths.state.load();

        let status = harness.status().await;
        assert_eq!(status.integration, IntegrationState::Disabled);
        assert!(!status.settings_applied);
        assert!(!dir.path().join("settings.json").exists());
        drop(foreign_lock);

        let contended_dir = tempfile::tempdir().unwrap();
        let contended = harness_with(&contended_dir, lock_path, AutoRestore::Blocked);
        contended.initialize_ca().unwrap();
        contended
            .paths
            .state
            .save(HarnessState {
                enabled: true,
                proxy_port: Some(41001),
                preferred_port: PortChoice::Unset,
                #[cfg(feature = "cursor-capture")]
                capture_enabled: false,
            })
            .unwrap();
        *contended.intent.write() = contended.paths.state.load();

        let status = contended.status().await;
        assert_eq!(status.integration, IntegrationState::Disabled);
        assert!(!contended_dir.path().join("settings.json").exists());
    }

    #[tokio::test]
    async fn enabling_fails_when_settings_point_to_a_live_foreign_proxy() {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let live_url = format!("http://127.0.0.1:{port}");
        let harness = harness(&dir);
        harness.initialize_ca().unwrap();
        harness
            .paths
            .settings
            .write_proxy_settings(&live_url)
            .unwrap();

        let err = harness
            .set_takeover(TakeoverIntent::Enabled)
            .await
            .unwrap_err();
        assert!(err.to_string().contains(&live_url), "{err}");
        assert!(
            harness
                .paths
                .settings
                .managed_state(Some(&live_url))
                .unwrap()
                .is_applied()
        );
        assert!(!harness.paths.state.load().enabled);
    }

    #[tokio::test]
    async fn cleanup_and_disable_do_not_clear_settings_owned_by_another_live_instance() {
        let dir = tempfile::tempdir().unwrap();
        let lock_path = dir.path().join("shared-takeover.lock");
        let LockOutcome::Acquired(foreign_lock) =
            FileLock::try_acquire(&lock_path, Some(dir.path())).unwrap()
        else {
            panic!("test lock acquisition must succeed");
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let live_url = format!("http://127.0.0.1:{port}");
        let harness = harness_with(&dir, lock_path, AutoRestore::Allowed);
        harness
            .paths
            .settings
            .write_proxy_settings(&live_url)
            .unwrap();
        *harness.intent.write() = HarnessState {
            enabled: true,
            proxy_port: Some(port),
            preferred_port: PortChoice::Unset,
            #[cfg(feature = "cursor-capture")]
            capture_enabled: false,
        };

        assert!(!harness.cleanup_stale_settings().await.unwrap());
        harness
            .set_takeover(TakeoverIntent::Disabled)
            .await
            .unwrap();
        assert!(
            harness
                .paths
                .settings
                .managed_state(Some(&live_url))
                .unwrap()
                .is_applied()
        );

        drop(foreign_lock);
        assert!(!harness.cleanup_stale_settings().await.unwrap());
        assert!(
            harness
                .paths
                .settings
                .managed_state(Some(&live_url))
                .unwrap()
                .is_applied()
        );
    }
}
