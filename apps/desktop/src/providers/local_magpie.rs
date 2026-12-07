//! Watches local Magpie storage files and maintains in-memory BYOK models.
//!
//! Primary source is `<cache_dir>/providers-state.json`, which Magpie GUI
//! writes atomically via temp + rename with resolved model metadata and zero
//! secrets. When `providers-state.json` is missing or older than Magpie's
//! config files (`providers.json`, `settings.json`, `plugin-providers.json`,
//! `plugins.json`, `logins.json`), synchronization falls back to querying the
//! local Magpie gateway `GET /v1/models` with the loopback token `"magpie"`.

use std::{
    collections::{HashMap, HashSet},
    env, fs,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, RecvTimeoutError},
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime},
};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::{Mutex, RwLock};
use serde::Deserialize;
use serde_json::Value;
use tokio::runtime::Handle;
use url::Url;

use crate::{Error, Result};

use super::{
    ModelPrice, ProviderModelSnapshot,
    adapters::ProtocolKind,
    client::HttpClients,
    fetch::{
        FetchedModel, RawMagpiePrice, canonical_efforts, fetch_magpie_models, parse_magpie_price,
    },
    store::{
        LOCAL_MAGPIE_DEFAULT_URL, LOCAL_MAGPIE_PROVIDER_ID, LocalMagpieConfig,
        LocalMagpieStatusSnapshot, ResolvedCallTarget, ResolvedTestTarget, Toggle,
        normalize_base_url,
    },
};

pub(super) const LOCAL_MAGPIE_TOKEN: &str = "magpie";
const WATCH_DEBOUNCE: Duration = Duration::from_millis(250);
const PARSE_RETRY_DELAY: Duration = Duration::from_millis(50);
const MAX_STATE_FILE_BYTES: u64 = 16 * 1024 * 1024;

const CONFIG_FRESHNESS_FILES: [&str; 5] = [
    "providers.json",
    "settings.json",
    "plugin-providers.json",
    "plugins.json",
    "logins.json",
];

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedPaths {
    config_dir: PathBuf,
    cache_dir: PathBuf,
}

#[derive(Clone, Debug, Default)]
struct LocalMagpieState {
    config: Option<LocalMagpieConfig>,
    config_dir: String,
    cache_dir: String,
    gateway_url: String,
    models: Vec<ProviderModelSnapshot>,
    synced_at_ms: Option<i64>,
    error: Option<String>,
}

enum WatchSignal {
    Event,
    Stop,
}

struct WatcherGuard {
    stop_tx: mpsc::Sender<WatchSignal>,
    watcher: Option<RecommendedWatcher>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for WatcherGuard {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(WatchSignal::Stop);
        self.watcher.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Live in-memory model catalog and file watcher for `LocalMagpie`.
pub(super) struct LocalMagpie {
    http: Arc<HttpClients>,
    state: Arc<RwLock<LocalMagpieState>>,
    watcher: Mutex<Option<WatcherGuard>>,
    runtime_handle: Mutex<Option<Handle>>,
}

impl std::fmt::Debug for LocalMagpie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let guard = self.state.read();
        f.debug_struct("LocalMagpie")
            .field("gateway_url", &guard.gateway_url)
            .field("model_count", &guard.models.len())
            .field("has_error", &guard.error.is_some())
            .finish_non_exhaustive()
    }
}

impl Drop for LocalMagpie {
    fn drop(&mut self) {
        self.watcher.lock().take();
    }
}

impl LocalMagpie {
    pub(super) fn new(http: Arc<HttpClients>) -> Self {
        Self {
            http,
            state: Arc::new(RwLock::new(LocalMagpieState {
                gateway_url: LOCAL_MAGPIE_DEFAULT_URL.to_owned(),
                ..LocalMagpieState::default()
            })),
            watcher: Mutex::new(None),
            runtime_handle: Mutex::new(None),
        }
    }

    pub(super) fn remember(&self, config: LocalMagpieConfig) {
        match resolve_paths(&config) {
            Ok(paths) => {
                let mut state = self.state.write();
                state.config = Some(config);
                state.config_dir = paths.config_dir.display().to_string();
                state.cache_dir = paths.cache_dir.display().to_string();
                if state.gateway_url.is_empty() {
                    LOCAL_MAGPIE_DEFAULT_URL.clone_into(&mut state.gateway_url);
                }
            }
            Err(error) => {
                let mut state = self.state.write();
                state.config = Some(config);
                state.error = Some(error.to_string());
            }
        }
    }

    pub(super) fn stop_watch(&self) {
        self.watcher.lock().take();
    }

    #[cfg(test)]
    pub(super) fn is_watching(&self) -> bool {
        self.watcher.lock().is_some()
    }

    pub(super) fn configure(&self, config: LocalMagpieConfig) {
        // Stop the old watcher first so no stale events race the new config.
        self.watcher.lock().take();

        let paths = match resolve_paths(&config) {
            Ok(paths) => paths,
            Err(error) => {
                let mut state = self.state.write();
                state.config = Some(config);
                state.models.clear();
                state.synced_at_ms = None;
                state.error = Some(error.to_string());
                return;
            }
        };

        {
            let mut state = self.state.write();
            state.config = Some(config);
            state.config_dir = paths.config_dir.display().to_string();
            state.cache_dir = paths.cache_dir.display().to_string();
            if state.gateway_url.is_empty() {
                LOCAL_MAGPIE_DEFAULT_URL.clone_into(&mut state.gateway_url);
            }
        }

        if let Ok(handle) = Handle::try_current() {
            *self.runtime_handle.lock() = Some(handle);
        }

        // Perform an immediate file-only sync so callers see cached models right
        // away without ever calling `block_on` on a Tokio worker thread.
        let handle = self.runtime_handle.lock().clone();
        match load_from_state_file_with_retry(&paths) {
            Ok(success) => apply_sync_outcome(&self.state, &paths, Ok(success)),
            Err(error) if handle.is_none() => {
                apply_sync_outcome(&self.state, &paths, Err(error));
            }
            Err(_) => {}
        }
        if !is_providers_state_fresh(&paths)
            && let Some(ref handle) = handle
        {
            let http = Arc::clone(&self.http);
            let state = Arc::clone(&self.state);
            let bg_paths = paths.clone();
            handle.spawn(async move {
                sync_async(&http, &state, &bg_paths).await;
            });
        }

        // Start watching Magpie directories for future changes.
        match start_watcher(
            paths,
            Arc::clone(&self.http),
            Arc::clone(&self.state),
            handle,
        ) {
            Ok(guard) => {
                *self.watcher.lock() = Some(guard);
            }
            Err(error) => {
                tracing::warn!(%error, "failed to watch Local Magpie directories");
                self.state.write().error = Some(format!("watch failed: {error}"));
            }
        }
    }

    pub(super) async fn reload_now(&self) {
        if let Ok(handle) = Handle::try_current() {
            *self.runtime_handle.lock() = Some(handle);
        }
        let paths = {
            let guard = self.state.read();
            let Some(config) = guard.config.as_ref() else {
                return;
            };
            match resolve_paths(config) {
                Ok(paths) => paths,
                Err(error) => {
                    drop(guard);
                    self.state.write().error = Some(error.to_string());
                    return;
                }
            }
        };
        sync_async(&self.http, &self.state, &paths).await;
    }

    pub(super) fn snapshot_overlay(
        &self,
    ) -> (
        String,
        Vec<ProviderModelSnapshot>,
        LocalMagpieStatusSnapshot,
    ) {
        let guard = self.state.read();
        let gateway_url = if guard.gateway_url.is_empty() {
            LOCAL_MAGPIE_DEFAULT_URL.to_owned()
        } else {
            guard.gateway_url.clone()
        };
        let status = LocalMagpieStatusSnapshot {
            config_dir: guard.config_dir.clone(),
            cache_dir: guard.cache_dir.clone(),
            gateway_url: gateway_url.clone(),
            synced_at_ms: guard.synced_at_ms,
            error: guard.error.clone(),
        };
        (gateway_url, guard.models.clone(), status)
    }

    pub(super) fn models(&self) -> (String, Vec<ProviderModelSnapshot>) {
        let guard = self.state.read();
        let gateway_url = if guard.gateway_url.is_empty() {
            LOCAL_MAGPIE_DEFAULT_URL.to_owned()
        } else {
            guard.gateway_url.clone()
        };
        (gateway_url, guard.models.clone())
    }

    pub(super) fn model_snapshot(
        &self,
        upstream_model_id: &str,
    ) -> Option<(String, ProviderModelSnapshot)> {
        let guard = self.state.read();
        let model = guard
            .models
            .iter()
            .find(|item| item.id == upstream_model_id)
            .cloned()?;
        let gateway_url = if guard.gateway_url.is_empty() {
            LOCAL_MAGPIE_DEFAULT_URL.to_owned()
        } else {
            guard.gateway_url.clone()
        };
        Some((gateway_url, model))
    }

    pub(super) fn price(&self, upstream_model_id: &str) -> Option<ModelPrice> {
        let guard = self.state.read();
        guard
            .models
            .iter()
            .find(|item| item.id == upstream_model_id)
            .and_then(|item| item.price.clone())
    }

    pub(super) fn resolve_call(
        &self,
        provider_name: &str,
        state: Toggle,
        upstream_model_id: &str,
    ) -> Result<ResolvedCallTarget> {
        if !state.is_enabled() {
            return Err(Error::Config(format!(
                "custom provider '{provider_name}' is disabled"
            )));
        }
        let guard = self.state.read();
        let model = guard
            .models
            .iter()
            .find(|item| item.id == upstream_model_id)
            .ok_or_else(|| {
                Error::NotFound(format!(
                    "custom model 'custom:{LOCAL_MAGPIE_PROVIDER_ID}/{upstream_model_id}' not found"
                ))
            })?;
        let base_url = if guard.gateway_url.is_empty() {
            LOCAL_MAGPIE_DEFAULT_URL.to_owned()
        } else {
            guard.gateway_url.clone()
        };
        Ok(ResolvedCallTarget {
            base_url,
            protocol: model.protocol.unwrap_or(ProtocolKind::OpenAiChat),
            upstream_model_id: model.id.clone(),
            max_output_tokens: model.max_output_tokens,
            context_window: model.context_window,
            system_prompt: None,
            headers: Vec::new(),
            secret: LOCAL_MAGPIE_TOKEN.to_owned(),
        })
    }

    pub(super) fn resolve_test(&self, upstream_model_id: &str) -> Result<ResolvedTestTarget> {
        let guard = self.state.read();
        let model = guard
            .models
            .iter()
            .find(|item| item.id == upstream_model_id)
            .ok_or_else(|| {
                Error::NotFound(format!(
                    "custom model '{LOCAL_MAGPIE_PROVIDER_ID}/{upstream_model_id}' not found"
                ))
            })?;
        let base_url = if guard.gateway_url.is_empty() {
            LOCAL_MAGPIE_DEFAULT_URL.to_owned()
        } else {
            guard.gateway_url.clone()
        };
        Ok(ResolvedTestTarget {
            base_url,
            protocol: model.protocol.unwrap_or(ProtocolKind::OpenAiChat),
            upstream_model_id: model.id.clone(),
            secret: LOCAL_MAGPIE_TOKEN.to_owned(),
        })
    }
}

fn start_watcher(
    paths: ResolvedPaths,
    http: Arc<HttpClients>,
    state: Arc<RwLock<LocalMagpieState>>,
    handle: Option<Handle>,
) -> std::result::Result<WatcherGuard, notify::Error> {
    let (tx, rx) = mpsc::channel();
    let event_tx = tx.clone();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        let Ok(event) = res else {
            return;
        };
        if event_touches_magpie_files(&event) {
            let _ = event_tx.send(WatchSignal::Event);
        }
    })?;

    for dir in watch_directories(&paths) {
        if let Err(error) = watcher.watch(&dir, RecursiveMode::NonRecursive) {
            tracing::debug!(dir = %dir.display(), %error, "cannot watch Magpie directory");
        }
    }

    let thread = thread::Builder::new()
        .name("local-magpie-watch".into())
        .spawn(move || {
            let mut dirty = false;
            loop {
                let signal = if dirty {
                    rx.recv_timeout(WATCH_DEBOUNCE)
                } else {
                    rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                };
                match signal {
                    Ok(WatchSignal::Event) => {
                        dirty = true;
                    }
                    Ok(WatchSignal::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => {
                        dirty = false;
                        sync_blocking(&http, &state, &paths, handle.as_ref());
                    }
                }
            }
        })
        .map_err(|error| notify::Error::generic(&error.to_string()))?;

    Ok(WatcherGuard {
        stop_tx: tx,
        watcher: Some(watcher),
        thread: Some(thread),
    })
}

fn watch_directories(paths: &ResolvedPaths) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for candidate in [
        paths.config_dir.clone(),
        paths.cache_dir.clone(),
        paths.cache_dir.join("models"),
    ] {
        if candidate.is_dir() && !dirs.contains(&candidate) {
            dirs.push(candidate);
        }
    }
    dirs
}

fn event_touches_magpie_files(event: &Event) -> bool {
    event.paths.iter().any(|path| is_watched_path(path))
}

fn is_watched_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    if matches!(
        name,
        "providers-state.json"
            | "providers.json"
            | "settings.json"
            | "plugin-providers.json"
            | "plugins.json"
            | "logins.json"
            | "gateway.json"
    ) {
        return true;
    }
    path.parent()
        .and_then(|parent| parent.file_name())
        .and_then(|parent| parent.to_str())
        == Some("models")
        && Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

fn sync_blocking(
    http: &Arc<HttpClients>,
    state: &Arc<RwLock<LocalMagpieState>>,
    paths: &ResolvedPaths,
    handle: Option<&Handle>,
) {
    let outcome = if is_providers_state_fresh(paths) {
        load_from_state_file_with_retry(paths)
    } else if let Some(handle) = handle {
        handle.block_on(load_stale_or_missing(http, paths))
    } else {
        load_from_state_file_with_retry(paths)
    };
    apply_sync_outcome(state, paths, outcome);
}

async fn sync_async(
    http: &Arc<HttpClients>,
    state: &Arc<RwLock<LocalMagpieState>>,
    paths: &ResolvedPaths,
) {
    let outcome = if is_providers_state_fresh(paths) {
        load_from_state_file_with_retry(paths)
    } else {
        load_stale_or_missing(http, paths).await
    };
    apply_sync_outcome(state, paths, outcome);
}

struct SyncSuccess {
    gateway_url: String,
    models: Vec<ProviderModelSnapshot>,
}

fn apply_sync_outcome(
    state: &Arc<RwLock<LocalMagpieState>>,
    paths: &ResolvedPaths,
    outcome: Result<SyncSuccess>,
) {
    let mut guard = state.write();
    guard.config_dir = paths.config_dir.display().to_string();
    guard.cache_dir = paths.cache_dir.display().to_string();
    match outcome {
        Ok(success) => {
            guard.gateway_url = success.gateway_url;
            guard.models = success.models;
            guard.synced_at_ms = Some(crate::time::now_ms());
            guard.error = None;
        }
        Err(error) => {
            // Keep the last valid model catalog on transient read/network errors
            // so active sessions do not drop mid-flight, while still surfacing the issue.
            guard.gateway_url = resolve_gateway_url(&paths.config_dir, None);
            guard.error = Some(error.to_string());
        }
    }
}

async fn load_stale_or_missing(http: &HttpClients, paths: &ResolvedPaths) -> Result<SyncSuccess> {
    let state_file = load_from_state_file_with_retry(paths);
    let state_gateway = state_file
        .as_ref()
        .ok()
        .map(|success| success.gateway_url.as_str());
    let gateway_url = resolve_gateway_url(&paths.config_dir, state_gateway);

    match fetch_gateway_models(http, &gateway_url).await {
        Ok(models) => Ok(SyncSuccess {
            gateway_url,
            models,
        }),
        Err(gateway_error) => match state_file {
            Ok(fallback) => {
                tracing::debug!(
                    %gateway_error,
                    "Magpie gateway unavailable; using providers-state.json fallback"
                );
                Ok(fallback)
            }
            Err(file_error) => Err(Error::Provider(format!(
                "{file_error}; gateway fallback failed: {gateway_error}"
            ))),
        },
    }
}

async fn fetch_gateway_models(
    http: &HttpClients,
    gateway_url: &str,
) -> Result<Vec<ProviderModelSnapshot>> {
    let url = Url::parse(gateway_url)
        .map_err(|error| Error::Config(format!("invalid Magpie gateway URL: {error}")))?;
    let client = http.client_for(&url)?;
    let fetched = fetch_magpie_models(&client, gateway_url, LOCAL_MAGPIE_TOKEN).await?;
    Ok(fetched.into_iter().map(snapshot_from_fetched).collect())
}

fn snapshot_from_fetched(model: FetchedModel) -> ProviderModelSnapshot {
    ProviderModelSnapshot {
        id: model.id,
        display_name: model.display_name,
        protocol: Some(model.protocol.unwrap_or(ProtocolKind::OpenAiChat)),
        images: model.images,
        max_output_tokens: model.max_output_tokens,
        context_window: model.context_window,
        price: model.price,
        efforts: model.efforts,
        fast: model.fast,
        system_prompt: None,
        headers: Vec::new(),
        enabled: true,
    }
}

fn is_providers_state_fresh(paths: &ResolvedPaths) -> bool {
    let Some(state_mtime) = file_mtime(&paths.cache_dir.join("providers-state.json")) else {
        return false;
    };
    let latest_config = CONFIG_FRESHNESS_FILES
        .iter()
        .filter_map(|name| file_mtime(&paths.config_dir.join(name)))
        .max();
    latest_config.is_none_or(|config_mtime| state_mtime >= config_mtime)
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn load_from_state_file_with_retry(paths: &ResolvedPaths) -> Result<SyncSuccess> {
    let state_path = paths.cache_dir.join("providers-state.json");
    match load_from_state_file(&paths.config_dir, &state_path) {
        Ok(success) => Ok(success),
        Err(first_error) if state_path.exists() => {
            thread::sleep(PARSE_RETRY_DELAY);
            load_from_state_file(&paths.config_dir, &state_path).or(Err(first_error))
        }
        Err(error) => Err(error),
    }
}

fn load_from_state_file(config_dir: &Path, state_path: &Path) -> Result<SyncSuccess> {
    let raw = read_bounded_text(state_path).map_err(|error| {
        Error::Storage(format!(
            "cannot read Magpie state file {}: {error}",
            state_path.display()
        ))
    })?;
    let parsed = parse_providers_state(&raw)?;
    let gateway_url = resolve_gateway_url(config_dir, parsed.gateway_url.as_deref());
    Ok(SyncSuccess {
        gateway_url,
        models: parsed.models,
    })
}

fn read_bounded_text(path: &Path) -> Result<String> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_STATE_FILE_BYTES {
        return Err(Error::Storage(format!(
            "Magpie file {} exceeds {} bytes",
            path.display(),
            MAX_STATE_FILE_BYTES
        )));
    }
    Ok(fs::read_to_string(path)?)
}

fn resolve_paths(config: &LocalMagpieConfig) -> Result<ResolvedPaths> {
    let config_dir = match config.config_dir.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => expand_tilde(raw)?,
        _ => default_config_dir()?,
    };
    let cache_dir = match config.cache_dir.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => expand_tilde(raw)?,
        _ if config
            .config_dir
            .as_deref()
            .is_some_and(|raw| !raw.trim().is_empty()) =>
        {
            let portable_cache = config_dir.join("cache");
            if portable_cache.is_dir() {
                portable_cache
            } else if config_dir.join("providers-state.json").is_file() {
                config_dir.clone()
            } else {
                default_cache_dir()?
            }
        }
        _ => default_cache_dir()?,
    };
    Ok(ResolvedPaths {
        config_dir,
        cache_dir,
    })
}

fn expand_tilde(raw: &str) -> Result<PathBuf> {
    if raw == "~" {
        return dirs::home_dir()
            .ok_or_else(|| Error::Storage("cannot determine home directory".into()));
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        let home = dirs::home_dir()
            .ok_or_else(|| Error::Storage("cannot determine home directory".into()))?;
        return Ok(home.join(rest));
    }
    Ok(PathBuf::from(raw))
}

fn default_config_dir() -> Result<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME") {
        let path = PathBuf::from(&xdg);
        if path.is_absolute() {
            return Ok(path.join("magpie"));
        }
    }
    let home = dirs::home_dir().ok_or_else(|| {
        Error::Storage("cannot determine home directory for Magpie config".into())
    })?;
    Ok(home.join(".config").join("magpie"))
}

fn default_cache_dir() -> Result<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CACHE_HOME") {
        let path = PathBuf::from(&xdg);
        if path.is_absolute() {
            return Ok(path.join("magpie"));
        }
    }
    let home = dirs::home_dir()
        .ok_or_else(|| Error::Storage("cannot determine home directory for Magpie cache".into()))?;
    Ok(home.join(".cache").join("magpie"))
}

#[derive(Debug, Deserialize)]
struct GatewayFile {
    #[serde(default)]
    addr: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MagpieSettingsFile {
    #[serde(default)]
    port: Option<u16>,
}

fn resolve_gateway_url(config_dir: &Path, state_gateway_url: Option<&str>) -> String {
    if let Some(url) = read_gateway_json_url(&config_dir.join("gateway.json")) {
        return url;
    }
    if let Some(url) = read_settings_port_url(&config_dir.join("settings.json")) {
        return url;
    }
    if let Some(raw) = state_gateway_url
        && let Ok(url) = normalize_base_url(raw)
    {
        return url;
    }
    LOCAL_MAGPIE_DEFAULT_URL.to_owned()
}

fn read_gateway_json_url(path: &Path) -> Option<String> {
    let raw = read_bounded_text(path).ok()?;
    let parsed: GatewayFile = serde_json::from_str(&raw).ok()?;
    let addr = parsed.addr?.trim().to_owned();
    if addr.is_empty() {
        return None;
    }
    loopback_url_from_addr(&addr)
}

fn loopback_url_from_addr(addr: &str) -> Option<String> {
    if let Ok(socket) = addr.parse::<SocketAddr>() {
        let ip = if socket.ip().is_unspecified() {
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
        } else {
            socket.ip()
        };
        let normalized = SocketAddr::new(ip, socket.port());
        return Some(format!("http://{normalized}"));
    }
    let (host, port_raw) = addr.rsplit_once(':')?;
    let port: u16 = port_raw.parse().ok()?;
    if port == 0 {
        return None;
    }
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() || host == "0.0.0.0" || host == "::" {
        Some(format!("http://127.0.0.1:{port}"))
    } else if host.contains(':') {
        Some(format!("http://[{host}]:{port}"))
    } else {
        Some(format!("http://{host}:{port}"))
    }
}

fn read_settings_port_url(path: &Path) -> Option<String> {
    let raw = read_bounded_text(path).ok()?;
    let parsed: MagpieSettingsFile = serde_json::from_str(&raw).ok()?;
    let port = parsed.port.filter(|value| *value > 0)?;
    Some(format!("http://127.0.0.1:{port}"))
}

#[derive(Debug, Deserialize)]
struct ProvidersStateRoot {
    #[serde(default)]
    providers: Option<ProvidersStateBody>,
}

#[derive(Debug, Deserialize)]
struct ProvidersStateBody {
    #[serde(default)]
    providers: Vec<MagpieProvider>,
    #[serde(default)]
    gateway: Option<MagpieGateway>,
}

#[derive(Debug, Deserialize)]
struct MagpieGateway {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    groups: Vec<MagpieGroup>,
}

#[derive(Debug, Deserialize)]
struct MagpieGroup {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    efforts: Vec<String>,
    #[serde(default)]
    images: bool,
    #[serde(default)]
    context: Option<u64>,
    #[serde(default)]
    output: Option<u64>,
    #[serde(default)]
    members: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors Magpie's providers-state.json provider flags directly"
)]
struct MagpieProvider {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    chat: String,
    #[serde(default)]
    responses: String,
    #[serde(default)]
    anthropic: String,
    #[serde(default)]
    gemini: String,
    #[serde(default)]
    decide: String,
    /// The model ids this provider answers decision (System One) requests for,
    /// as Magpie's `providers-state.json` lists them.
    #[serde(default)]
    deciders: Vec<String>,
    #[serde(default, rename = "baseAPI")]
    base_api: Option<String>,
    #[serde(default)]
    speaks: Vec<String>,
    #[serde(default)]
    ready: bool,
    #[serde(default)]
    off: bool,
    #[serde(default)]
    unlisted: bool,
    #[serde(default, rename = "noModels")]
    no_models: bool,
    #[serde(default, rename = "priceRate")]
    price_rate: Option<f64>,
    #[serde(default, rename = "keptBy")]
    kept_by: HashMap<String, Vec<String>>,
    #[serde(default)]
    account: Option<Value>,
    #[serde(default)]
    models: Vec<MagpieModel>,
}

#[derive(Debug, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors Magpie's providers-state.json model flags directly"
)]
struct MagpieModel {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    default: String,
    #[serde(default)]
    plain: String,
    #[serde(default)]
    efforts: Vec<String>,
    #[serde(default)]
    kept: Vec<String>,
    #[serde(default)]
    reasonless: bool,
    #[serde(default)]
    images: bool,
    #[serde(default)]
    on: bool,
    #[serde(default)]
    context: Option<u64>,
    #[serde(default)]
    output: Option<u64>,
    #[serde(default)]
    listed: Option<u64>,
    #[serde(default, rename = "listedOutput")]
    listed_output: Option<u64>,
    #[serde(default)]
    api: Option<String>,
    #[serde(default)]
    auto: Vec<String>,
    #[serde(default, rename = "noAPI")]
    no_api: bool,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    disabled: String,
    #[serde(default, rename = "canFast")]
    can_fast: bool,
    #[serde(default, rename = "fastOffered")]
    fast_offered: bool,
    #[serde(default)]
    price: Option<RawMagpiePrice>,
    #[serde(default)]
    list: Option<RawMagpiePrice>,
    #[serde(default, rename = "remoteList")]
    remote_list: bool,
}

struct ParsedState {
    gateway_url: Option<String>,
    models: Vec<ProviderModelSnapshot>,
}

fn parse_providers_state(raw: &str) -> Result<ParsedState> {
    let root: ProvidersStateRoot = serde_json::from_str(raw).map_err(|error| {
        Error::Storage(format!("cannot parse Magpie providers-state.json: {error}"))
    })?;
    let body = root.providers.ok_or_else(|| {
        Error::Storage("Magpie providers-state.json is missing 'providers'".into())
    })?;

    let mut provider_models = Vec::new();
    let mut protocols_by_id: HashMap<String, ProtocolKind> = HashMap::new();

    for provider in &body.providers {
        if !provider_is_exposed(provider) {
            continue;
        }
        let provider_id = provider.id.trim();
        if provider_id.is_empty() {
            continue;
        }
        let provider_name = if provider.name.trim().is_empty() {
            provider_id
        } else {
            provider.name.trim()
        };
        for model in &provider.models {
            if !model_is_exposed(provider, model) {
                continue;
            }
            let model_id = model.id.trim();
            if model_id.is_empty() {
                continue;
            }
            let full_id = format!("{provider_id}/{model_id}");
            let snapshot = convert_magpie_model(provider, provider_name, model, full_id);
            if let Some(protocol) = snapshot.protocol {
                protocols_by_id.insert(snapshot.id.clone(), protocol);
            }
            provider_models.push(snapshot);
        }
    }

    let mut combined = Vec::new();
    let mut seen = HashSet::new();

    if let Some(gateway) = &body.gateway {
        for group in &gateway.groups {
            let id = group.id.trim().to_owned();
            if id.is_empty() || !seen.insert(id.clone()) {
                continue;
            }
            combined.push(convert_magpie_group(group, id, &protocols_by_id));
        }
    }

    for model in provider_models {
        if seen.insert(model.id.clone()) {
            combined.push(model);
        }
    }

    let gateway_url = body.gateway.and_then(|gateway| gateway.url);
    Ok(ParsedState {
        gateway_url,
        models: combined,
    })
}

fn provider_is_exposed(provider: &MagpieProvider) -> bool {
    if provider.off || !provider.ready || provider.unlisted || provider.no_models {
        return false;
    }
    let decide_only = provider.account.is_none()
        && provider.chat.trim().is_empty()
        && provider.responses.trim().is_empty()
        && provider.anthropic.trim().is_empty()
        && provider.gemini.trim().is_empty()
        && !provider.decide.trim().is_empty();
    !decide_only
}

fn model_is_exposed(provider: &MagpieProvider, model: &MagpieModel) -> bool {
    if !model.on || !model.disabled.trim().is_empty() || model.no_api {
        return false;
    }
    if matches!(
        model.kind.trim().to_ascii_lowercase().as_str(),
        "image" | "video" | "decision" | "embedding" | "rerank"
    ) {
        return false;
    }
    if provider
        .kept_by
        .get(model.id.trim())
        .is_some_and(|groups| !groups.is_empty())
    {
        return false;
    }
    true
}

fn convert_magpie_model(
    provider: &MagpieProvider,
    provider_name: &str,
    model: &MagpieModel,
    full_id: String,
) -> ProviderModelSnapshot {
    let base_name = [model.name.trim(), model.default.trim(), model.id.trim()]
        .into_iter()
        .find(|candidate| !candidate.is_empty())
        .unwrap_or(&full_id);

    let suffix = format!(" · {provider_name}");
    let display_name = if !model.plain.trim().is_empty() || base_name.ends_with(&suffix) {
        base_name.to_owned()
    } else {
        format!("{base_name}{suffix}")
    };

    let protocol = resolve_model_protocol(provider, model);
    let context_window = positive_u64(model.context).or_else(|| positive_u64(model.listed));
    let max_output_tokens =
        positive_u64(model.output).or_else(|| positive_u64(model.listed_output));
    let efforts = if model.reasonless {
        None
    } else {
        let source = if model.kept.is_empty() {
            &model.efforts
        } else {
            &model.kept
        };
        canonical_efforts(source)
    };
    let price = model
        .price
        .as_ref()
        .and_then(|raw| parse_magpie_price(raw, 1.0))
        .or_else(|| {
            let raw = model.list.as_ref()?;
            let rate = if model.remote_list {
                1.0
            } else {
                provider
                    .price_rate
                    .filter(|value| value.is_finite() && *value > 0.0)
                    .unwrap_or(1.0)
            };
            parse_magpie_price(raw, rate)
        });

    ProviderModelSnapshot {
        id: full_id,
        display_name,
        protocol: Some(protocol),
        images: model.images,
        max_output_tokens,
        context_window,
        price,
        efforts,
        fast: model.can_fast || model.fast_offered,
        system_prompt: None,
        headers: Vec::new(),
        enabled: true,
    }
}

fn convert_magpie_group(
    group: &MagpieGroup,
    id: String,
    protocols_by_id: &HashMap<String, ProtocolKind>,
) -> ProviderModelSnapshot {
    let display_name = if group.name.trim().is_empty() {
        id.clone()
    } else {
        group.name.trim().to_owned()
    };
    let member_protocols: Vec<ProtocolKind> = group
        .members
        .iter()
        .filter_map(|member| protocols_by_id.get(member.trim()).copied())
        .collect();
    let protocol = if !member_protocols.is_empty()
        && member_protocols
            .iter()
            .all(|kind| *kind == ProtocolKind::OpenAiResponses)
    {
        ProtocolKind::OpenAiResponses
    } else {
        ProtocolKind::OpenAiChat
    };

    ProviderModelSnapshot {
        id,
        display_name,
        protocol: Some(protocol),
        images: group.images,
        max_output_tokens: positive_u64(group.output),
        context_window: positive_u64(group.context),
        price: None,
        efforts: canonical_efforts(&group.efforts),
        fast: false,
        system_prompt: None,
        headers: Vec::new(),
        enabled: true,
    }
}

fn positive_u64(value: Option<u64>) -> Option<u64> {
    value.filter(|tokens| *tokens > 0)
}

fn protocol_from_name(raw: &str) -> Option<ProtocolKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "chat" | "openai-chat" => Some(ProtocolKind::OpenAiChat),
        "responses" | "openai-responses" => Some(ProtocolKind::OpenAiResponses),
        "anthropic" | "messages" => Some(ProtocolKind::Anthropic),
        _ => None,
    }
}

fn resolve_model_protocol(provider: &MagpieProvider, model: &MagpieModel) -> ProtocolKind {
    // A model Magpie lists among the provider's deciders answers the decision
    // (System One) endpoint, so it is not a chat model even when the provider
    // otherwise speaks `chat`. Without this the model would be called through
    // `/chat/completions`, and the Auto-Review picker would rank it last.
    let model_id = model.id.trim();
    if !model_id.is_empty()
        && provider
            .deciders
            .iter()
            .any(|decider| decider.trim() == model_id)
    {
        return ProtocolKind::SystemOne;
    }
    if let Some(explicit) = model.api.as_deref().and_then(protocol_from_name) {
        return explicit;
    }
    let auto_candidates: Vec<ProtocolKind> = model
        .auto
        .iter()
        .filter_map(|name| protocol_from_name(name))
        .collect();
    if !auto_candidates.is_empty() {
        return choose_protocol(&auto_candidates, &model.id, provider.base_api.as_deref());
    }
    if let Some(base) = provider.base_api.as_deref().and_then(protocol_from_name) {
        return base;
    }
    let speak_candidates: Vec<ProtocolKind> = provider
        .speaks
        .iter()
        .filter_map(|name| protocol_from_name(name))
        .collect();
    if !speak_candidates.is_empty() {
        return choose_protocol(&speak_candidates, &model.id, provider.base_api.as_deref());
    }
    ProtocolKind::OpenAiChat
}

fn choose_protocol(
    candidates: &[ProtocolKind],
    model_id: &str,
    base_api: Option<&str>,
) -> ProtocolKind {
    if candidates.len() == 1 {
        return candidates[0];
    }
    let tail = model_id
        .rsplit('/')
        .next()
        .unwrap_or(model_id)
        .trim()
        .to_ascii_lowercase();
    if tail.starts_with("claude-") && candidates.contains(&ProtocolKind::Anthropic) {
        return ProtocolKind::Anthropic;
    }
    if is_responses_family(&tail) && candidates.contains(&ProtocolKind::OpenAiResponses) {
        return ProtocolKind::OpenAiResponses;
    }
    if let Some(base) = base_api.and_then(protocol_from_name)
        && candidates.contains(&base)
    {
        return base;
    }
    candidates[0]
}

fn is_responses_family(tail: &str) -> bool {
    if tail.starts_with("gpt-") || tail.starts_with("codex") || tail.starts_with("grok") {
        return true;
    }
    matches!(tail.as_bytes(), [b'o', b'1'..=b'9', ..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::ProviderStore;

    const SAMPLE_PROVIDERS_STATE_JSON: &str = r#"{
            "version": "0.1.5627",
            "providers": {
                "providers": [
                    {
                        "id": "aihub-openai",
                        "name": "AIHub",
                        "baseAPI": "responses",
                        "speaks": ["chat", "responses"],
                        "ready": true,
                        "off": false,
                        "unlisted": false,
                        "priceRate": 0.5,
                        "keptBy": { "gpt-hidden": ["group/hidden"] },
                        "models": [
                            {
                                "id": "gpt-6-astra",
                                "name": "GPT-6 Astra",
                                "on": true,
                                "context": 922000,
                                "output": 128000,
                                "images": true,
                                "efforts": ["low", "medium", "high", "xhigh", "max", "ultra"],
                                "canFast": true,
                                "list": {
                                    "input": 10.0,
                                    "output": 50.0,
                                    "cache_read": 1.0,
                                    "cache_write": 12.5,
                                    "tiers": [{ "above": 272000, "input": 20.0, "output": 75.0, "cache_read": 2.0, "cache_write": 25.0 }]
                                }
                            },
                            {
                                "id": "gpt-override",
                                "name": "GPT Override",
                                "on": true,
                                "api": "chat",
                                "kept": ["low", "high"],
                                "price": { "input": 3.0, "output": 9.0, "cache_read": 0.0, "cache_write": 0.0 },
                                "list": { "input": 10.0, "output": 50.0 }
                            },
                            { "id": "gpt-hidden", "name": "Hidden", "on": true },
                            { "id": "gpt-off", "name": "Off", "on": false },
                            { "id": "gpt-disabled", "name": "Disabled", "on": true, "disabled": "glob-*" },
                            { "id": "gpt-noapi", "name": "NoAPI", "on": true, "noAPI": true },
                            { "id": "flux-1", "name": "Flux", "on": true, "kind": "image" }
                        ]
                    },
                    {
                        "id": "runtoken",
                        "name": "runToken",
                        "ready": true,
                        "off": false,
                        "speaks": ["anthropic"],
                        "baseAPI": "anthropic",
                        "models": [
                            {
                                "id": "claude-opus-5-5",
                                "name": "Claude Opus 5.5",
                                "on": true,
                                "context": 1000000,
                                "output": 128000,
                                "images": true,
                                "list": { "input": 4.0, "output": 20.0, "cache_read": 0.2, "cache_write": 5.0, "cache_write_1h": 8.0 }
                            }
                        ]
                    },
                    {
                        "id": "switched-off",
                        "name": "Off Provider",
                        "ready": true,
                        "off": true,
                        "models": [{ "id": "m1", "on": true }]
                    },
                    {
                        "id": "unlisted-prov",
                        "name": "Unlisted",
                        "ready": true,
                        "unlisted": true,
                        "models": [{ "id": "m2", "on": true }]
                    },
                    {
                        "id": "decider",
                        "name": "Decider",
                        "ready": true,
                        "decide": "https://decide.example",
                        "models": [{ "id": "jev", "on": true }]
                    }
                ],
                "gateway": {
                    "url": "http://127.0.0.1:4100",
                    "groups": [
                        {
                            "id": "group/fast-gpt",
                            "name": "Fast GPT",
                            "efforts": ["low", "medium"],
                            "images": true,
                            "context": 500000,
                            "output": 64000,
                            "members": ["aihub-openai/gpt-6-astra"]
                        }
                    ]
                }
            }
        }"#;

    #[test]
    fn parses_providers_state_filtering_disabled_unlisted_and_media_models() {
        let parsed = parse_providers_state(SAMPLE_PROVIDERS_STATE_JSON).unwrap();
        assert_eq!(parsed.gateway_url.as_deref(), Some("http://127.0.0.1:4100"));
        let ids: Vec<&str> = parsed.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "group/fast-gpt",
                "aihub-openai/gpt-6-astra",
                "aihub-openai/gpt-override",
                "runtoken/claude-opus-5-5",
            ]
        );

        let group = &parsed.models[0];
        assert_eq!(group.display_name, "Fast GPT");
        assert_eq!(group.protocol, Some(ProtocolKind::OpenAiResponses));
        assert_eq!(group.efforts, Some(vec!["low".into(), "medium".into()]));

        let astra = &parsed.models[1];
        assert_eq!(astra.display_name, "GPT-6 Astra · AIHub");
        assert_eq!(astra.protocol, Some(ProtocolKind::OpenAiResponses));
        assert_eq!(astra.context_window, Some(922_000));
        assert_eq!(astra.max_output_tokens, Some(128_000));
        assert!(astra.fast);
        assert_eq!(astra.efforts, None);
        let astra_price = astra.price.as_ref().unwrap();
        assert!((astra_price.input - 5.0).abs() < 1e-9);
        assert!((astra_price.tiers[0].input - 10.0).abs() < 1e-9);

        let overridden = &parsed.models[2];
        assert_eq!(overridden.protocol, Some(ProtocolKind::OpenAiChat));
        assert_eq!(overridden.efforts, Some(vec!["low".into(), "high".into()]));
        assert!((overridden.price.as_ref().unwrap().input - 3.0).abs() < 1e-9);

        let claude = &parsed.models[3];
        assert_eq!(claude.protocol, Some(ProtocolKind::Anthropic));
        assert_eq!(claude.price.as_ref().unwrap().cache_write_1h, Some(8.0));
    }

    #[test]
    fn marks_magpie_deciders_as_system_one_even_when_the_provider_speaks_chat() {
        // Mirror the real `openrouter` provider: it speaks chat and also lists
        // decision models under `deciders`; those models carry no `api`/`kind`,
        // so only the `deciders` membership tells them apart from chat models.
        let state = r#"{"version":"1","providers":{"providers":[
            {
                "id": "openrouter",
                "name": "OpenRouter",
                "ready": true,
                "chat": "https://openrouter.ai/api/v1",
                "decide": "https://openrouter.ai/api/v1",
                "speaks": ["chat", "anthropic"],
                "deciders": ["perplexity/pplx-decider-v1.3:free", "typesafe/jev-1.14"],
                "models": [
                    { "id": "perplexity/pplx-decider-v1.3:free", "on": true },
                    { "id": "typesafe/jev-1.14", "on": true },
                    { "id": "nvidia/nemotron-3.5-lightning:free", "on": true }
                ]
            }
        ]}}"#;
        let parsed = parse_providers_state(state).unwrap();
        let protocol = |id: &str| {
            parsed
                .models
                .iter()
                .find(|model| model.id == id)
                .and_then(|model| model.protocol)
        };
        assert_eq!(
            protocol("openrouter/perplexity/pplx-decider-v1.3:free"),
            Some(ProtocolKind::SystemOne)
        );
        assert_eq!(
            protocol("openrouter/typesafe/jev-1.14"),
            Some(ProtocolKind::SystemOne)
        );
        assert_eq!(
            protocol("openrouter/nvidia/nemotron-3.5-lightning:free"),
            Some(ProtocolKind::OpenAiChat),
            "a model outside `deciders` stays on the provider's chat protocol"
        );
    }

    #[test]
    fn resolves_gateway_url_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path();

        assert_eq!(
            resolve_gateway_url(cfg, Some("http://127.0.0.1:4567/")),
            "http://127.0.0.1:4567"
        );
        assert_eq!(resolve_gateway_url(cfg, None), "http://127.0.0.1:3425");

        fs::write(cfg.join("settings.json"), r#"{"port": 4444}"#).unwrap();
        assert_eq!(
            resolve_gateway_url(cfg, Some("http://127.0.0.1:4567")),
            "http://127.0.0.1:4444"
        );

        fs::write(cfg.join("gateway.json"), r#"{"addr":"0.0.0.0:10100"}"#).unwrap();
        assert_eq!(resolve_gateway_url(cfg, None), "http://127.0.0.1:10100");

        fs::write(cfg.join("gateway.json"), r#"{"addr":"[::]:5555"}"#).unwrap();
        assert_eq!(resolve_gateway_url(cfg, None), "http://127.0.0.1:5555");
    }

    #[tokio::test]
    async fn watcher_updates_in_memory_models_on_atomic_rename_without_persisting_them() {
        let dir = tempfile::tempdir().unwrap();
        let providers_path = dir.path().join("providers.json");
        let cfg_dir = dir.path().join("magpie-cfg");
        let cache_dir = dir.path().join("magpie-cache");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();

        let state_v1 = r#"{"version":"1","providers":{"providers":[{"id":"p1","name":"P1","ready":true,"speaks":["chat"],"models":[{"id":"m1","name":"Model 1","on":true}]}],"gateway":{"url":"http://127.0.0.1:3425","groups":[]}}}"#;
        fs::write(cache_dir.join("providers-state.json"), state_v1).unwrap();

        let store = ProviderStore::at_with_local_magpie(
            providers_path.clone(),
            cfg_dir.to_str().unwrap(),
            cache_dir.to_str().unwrap(),
        )
        .unwrap();
        let snap = store.snapshot();
        assert_eq!(snap.providers[0].id, LOCAL_MAGPIE_PROVIDER_ID);
        assert!(!snap.providers[0].enabled);
        assert!(
            snap.providers[0].models.is_empty(),
            "Local Magpie starts with no models"
        );
        assert!(
            store.configured_models().is_empty(),
            "a disabled provider configures no models"
        );
        assert!(!store.local_magpie_watching());
        let snap = store
            .set_provider_enabled(LOCAL_MAGPIE_PROVIDER_ID, crate::providers::Toggle::Enabled)
            .await
            .unwrap();
        assert!(store.local_magpie_watching());
        assert_eq!(snap.providers[0].models.len(), 1);
        assert_eq!(snap.providers[0].models[0].id, "p1/m1");

        // `providers.json` must never persist Local Magpie models or keys.
        let persisted = fs::read_to_string(&providers_path).unwrap();
        assert!(!persisted.contains("p1/m1"), "{persisted}");

        // Atomic write via temp + rename updates memory automatically.
        let state_v2 = r#"{"version":"1","providers":{"providers":[{"id":"p1","name":"P1","ready":true,"speaks":["chat"],"models":[{"id":"m1","name":"Model 1","on":true},{"id":"m2","name":"Model 2","on":true}]}],"gateway":{"url":"http://127.0.0.1:3425","groups":[]}}}"#;
        let tmp = cache_dir.join("providers-state.json.tmp");
        fs::write(&tmp, state_v2).unwrap();
        fs::rename(&tmp, cache_dir.join("providers-state.json")).unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let models = store.configured_models();
            if models.len() == 2 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for notify watcher to load m2, got {models:?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        store
            .set_provider_enabled(LOCAL_MAGPIE_PROVIDER_ID, crate::providers::Toggle::Disabled)
            .await
            .unwrap();
        assert!(!store.local_magpie_watching());
        assert_eq!(store.snapshot().providers[0].models.len(), 2);
        assert!(
            store.configured_models().is_empty(),
            "a disabled provider configures no models"
        );

        let state_v3 = r#"{"version":"1","providers":{"providers":[{"id":"p1","name":"P1","ready":true,"speaks":["chat"],"models":[{"id":"m1","name":"Model 1","on":true},{"id":"m2","name":"Model 2","on":true},{"id":"m3","name":"Model 3","on":true}]}],"gateway":{"url":"http://127.0.0.1:3425","groups":[]}}}"#;
        let tmp = cache_dir.join("providers-state.json.tmp");
        fs::write(&tmp, state_v3).unwrap();
        fs::rename(&tmp, cache_dir.join("providers-state.json")).unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(store.snapshot().providers[0].models.len(), 2);
        assert!(!store.local_magpie_watching());
    }

    #[tokio::test]
    async fn falls_back_to_gateway_models_when_state_file_is_missing_or_stale() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0_u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    assert!(
                        req.to_ascii_lowercase()
                            .contains("authorization: bearer magpie"),
                        "missing loopback magpie bearer token: {req}"
                    );
                    let body = r#"{"data":[{"id":"live/model-a","magpie_label":"Live Model A","magpie_prefers":"/v1/responses","context_window":200000,"max_output_tokens":32000,"modalities":{"input":["text","image"]},"reasoning_levels":["low","high"],"service_tiers":["priority"],"magpie_price":{"input":1.5,"output":6.0,"cache_read":0.15,"cache_write":1.8,"tiers":[{"above":100000,"input":3.0,"output":12.0,"cache_read":0.3,"cache_write":3.6}]}}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let cfg_dir = dir.path().join("cfg");
        let cache_dir = dir.path().join("cache");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();
        fs::write(
            cfg_dir.join("gateway.json"),
            format!(r#"{{"addr":"{addr}"}}"#),
        )
        .unwrap();

        let store = ProviderStore::at_with_local_magpie(
            dir.path().join("providers.json"),
            cfg_dir.to_str().unwrap(),
            cache_dir.to_str().unwrap(),
        )
        .unwrap();
        assert!(!store.local_magpie_watching());
        let snap = store.sync_local_magpie().await.unwrap();
        assert!(!store.local_magpie_watching());

        assert_eq!(snap.providers[0].models.len(), 1);
        let model = &snap.providers[0].models[0];
        assert_eq!(model.id, "live/model-a");
        assert_eq!(model.display_name, "Live Model A");
        assert_eq!(model.protocol, Some(ProtocolKind::OpenAiResponses));
        assert!(model.images);
        assert!(model.fast);
        assert!((model.price.as_ref().unwrap().input - 1.5).abs() < 1e-9);

        // Now write a stale providers-state.json older than providers.json -> still asks gateway.
        let stale_state = r#"{"version":"1","providers":{"providers":[{"id":"stale","name":"Stale","ready":true,"models":[{"id":"old","on":true}]}],"gateway":{"groups":[]}}}"#;
        fs::write(cache_dir.join("providers-state.json"), stale_state).unwrap();
        thread::sleep(Duration::from_millis(30));
        fs::write(cfg_dir.join("providers.json"), r#"{"providers":[]}"#).unwrap();

        let refreshed = store.sync_local_magpie().await.unwrap();
        assert_eq!(refreshed.providers[0].models[0].id, "live/model-a");

        // Stop the gateway: stale state file becomes the fallback rather than failing.
        server_task.abort();
        let _ = server_task.await;
        let fallback = store.sync_local_magpie().await.unwrap();
        assert_eq!(fallback.providers[0].models[0].id, "stale/old");
    }

    async fn setup_temp_local_magpie_store(
        gateway_addr: Option<SocketAddr>,
    ) -> (tempfile::TempDir, ProviderStore, String) {
        let dir = tempfile::tempdir().unwrap();
        let cfg_dir = dir.path().join("cfg");
        let cache_dir = dir.path().join("cache");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();
        if let Some(addr) = gateway_addr {
            fs::write(
                cfg_dir.join("gateway.json"),
                format!(r#"{{"addr":"{addr}"}}"#),
            )
            .unwrap();
        }
        fs::write(
            cache_dir.join("providers-state.json"),
            r#"{"version":"1","providers":{"providers":[{"id":"runtoken","name":"runToken","ready":true,"baseAPI":"anthropic","speaks":["anthropic"],"models":[{"id":"claude-opus-5-5","name":"Claude Opus 5.5","on":true}]}],"gateway":{"groups":[]}}}"#,
        )
        .unwrap();

        let store = ProviderStore::at_with_local_magpie(
            dir.path().join("providers.json"),
            cfg_dir.to_str().unwrap(),
            cache_dir.to_str().unwrap(),
        )
        .unwrap();
        let pid = LOCAL_MAGPIE_PROVIDER_ID.to_owned();
        store
            .set_provider_enabled(&pid, crate::providers::Toggle::Enabled)
            .await
            .unwrap();
        (dir, store, pid)
    }

    #[tokio::test]
    async fn enforces_read_only_guards_on_local_magpie() {
        use crate::providers::{AddModelInput, ModelUpdate, Toggle};

        let (_dir, store, pid) = setup_temp_local_magpie_store(None).await;

        assert!(store.delete_provider(&pid).is_err());
        assert!(
            store
                .update_provider(
                    &pid,
                    "Renamed",
                    "https://example.com",
                    ProtocolKind::OpenAiChat
                )
                .is_err()
        );
        assert!(store.add_key(&pid, "k", "sk-12345678").is_err());
        assert!(store.update_key(&pid, "k1", "k", None).is_err());
        assert!(store.set_key_enabled(&pid, "k1", Toggle::Disabled).is_err());
        assert!(store.remove_key(&pid, "k1").is_err());
        assert!(
            store
                .add_models(
                    &pid,
                    vec![AddModelInput {
                        id: "extra".into(),
                        ..AddModelInput::default()
                    }]
                )
                .is_err()
        );
        assert!(
            store
                .update_models(
                    &pid,
                    vec![ModelUpdate {
                        model_id: "runtoken/claude-opus-5-5".into(),
                        display_name: "Edited".into(),
                        protocol: None,
                        images: false,
                        max_output_tokens: None,
                        context_window: None,
                        price: None,
                        efforts: None,
                        fast: false,
                        system_prompt: None,
                        headers: Vec::new(),
                    }]
                )
                .is_err()
        );
        assert!(
            store
                .set_model_enabled(&pid, "runtoken/claude-opus-5-5", Toggle::Disabled)
                .is_err()
        );
        assert!(
            store
                .set_models_enabled(&pid, &["runtoken/claude-opus-5-5".into()], Toggle::Disabled)
                .is_err()
        );
        assert!(
            store
                .remove_model(&pid, "runtoken/claude-opus-5-5")
                .is_err()
        );
        assert!(store.fetch_models(&pid).await.is_err());
    }

    #[tokio::test]
    async fn streams_local_magpie_model_via_discovered_gateway() {
        use futures_util::StreamExt;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_util::sync::CancellationToken;

        use crate::{
            model::{
                ContentPart, ModelInvocation, ModelRequest, ModelSpec, NativeWebSearch,
                ProjectedContent, ProjectedMessage, PromptSpec, Role,
            },
            provider::ModelEvent,
            providers::store::custom_model_id,
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (req_tx, req_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0_u8; 8192];
            let read = socket.read(&mut buf).await.unwrap();
            let raw_req = String::from_utf8_lossy(&buf[..read]).into_owned();
            let _ = req_tx.send(raw_req);
            let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":3}}}\n\n\
                       event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
                       event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"pong\"}}\n\n\
                       event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
                       event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n\
                       event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                sse.len()
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
        });

        let (_dir, store, pid) = setup_temp_local_magpie_store(Some(addr)).await;
        let full_id = custom_model_id(&pid, "runtoken/claude-opus-5-5");
        let invocation = ModelInvocation {
            call_id: "c1".into(),
            run_id: "r1".into(),
            conversation_id: "conv1".into(),
            provider_call_index: 0,
            request: ModelRequest {
                prompt: PromptSpec {
                    instructions: "hi".into(),
                    tools: Vec::new(),
                    web_search: NativeWebSearch::Disabled,
                },
                model: ModelSpec::new(&full_id),
                history: vec![ProjectedMessage {
                    message_id: "m1".into(),
                    role: Role::User,
                    content: ProjectedContent::Parts(vec![ContentPart::Text {
                        text: "ping".into(),
                    }]),
                }],
            },
        };
        let events: Vec<_> = store
            .stream_model(invocation, CancellationToken::new(), None)
            .collect()
            .await;
        let items: Vec<_> = events.into_iter().map(Result::unwrap).collect();
        assert!(
            items
                .iter()
                .any(|event| matches!(event, ModelEvent::TextDelta(text) if text == "pong"))
        );
        let raw_req = req_rx.await.unwrap();
        assert!(
            raw_req.to_ascii_lowercase().contains("x-api-key: magpie"),
            "{raw_req}"
        );
        assert!(raw_req.contains("POST /v1/messages"), "{raw_req}");
    }
}
