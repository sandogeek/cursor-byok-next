//! The app's Rust code: what `App.tsx` imports from `cursor-byok-next/native`. Their
//! TypeScript declarations are generated from these types into
//! `.nsh/types/cursor-byok-next/native.d.ts`.
//!
//! `harness/` is the port of cursor-byok's `local_app`: it is what makes Cursor
//! willing to talk to this app (proxy, CA, local account). The screens that
//! drive it come next; this file is the typed boundary they will call.

pub mod backend;
pub mod calls;
pub mod desktop;
pub mod error;
pub mod harness;
pub mod loop_service;
pub mod model;
pub mod plugins;
pub mod protocol;
pub mod provider;
pub mod providers;
mod saturating;
mod storage;
mod time;

pub use error::{Error, Result};

use std::sync::{Arc, OnceLock};

#[expect(
    unused_imports,
    reason = "re-exported to the TSX boundary and macro output"
)]
use nsh_core::{
    JsonValue,
    element::{JsHost, JsIn, JsOwned, JsValue, PropError, TsTypes},
    i18n::Translations,
    prelude::*,
};
use parking_lot::Mutex;
use tokio::sync::watch;

use self::backend::Backend;
use self::calls::{CallStatus, CallStore, PayloadStorage};
pub use self::desktop::{AppAppearance, WindowPresence};
use self::harness::{
    CaState as HarnessCa, CursorHarness, Error as HarnessError, HarnessPaths, HarnessStatus,
    IntegrationState as HarnessIntegration,
};
use self::plugins::{
    ActionTarget as HostActionTarget, CommandExecutionResult as HostCommandResult,
    PackagePreview as HostPackagePreview, PermissionChangeKind as HostPermissionChangeKind,
    PermissionDiff as HostPermissionDiff, PermissionFingerprint as HostPermissionFingerprint,
    PluginActionDescriptor as HostAction, PluginDescriptor as HostPlugin, PluginHost,
    PluginModelDescriptor as HostModel, PluginProviderDescriptor as HostProvider,
    PluginResourceDescriptor as HostResource, PluginResourceView as HostResourceView,
    PluginSnapshot as HostSnapshot, PluginViewDescriptor as HostView,
    ResourceState as HostResourceState,
};
pub use self::providers::{
    CustomProviderView, DetectModelsView, DetectionView, FetchedModelView, ModelDetectionView,
    ProtocolKind, ProviderCreateResult, ProviderKeyView, ProviderModelView, Providers,
    ProvidersSnapshot,
};

/// The crate's UI set (`nsh.json` `"rust"`).
#[native_module("cursor-byok-next/native")]
fn native(registry: &mut Registry) {
    registry
        .class::<Harness>()
        .class::<Plugins>()
        .class::<Providers>()
        .class::<Calls>()
        .class::<Desktop>()
        .class::<Models>();
}

/// The model picker's own settings, as the settings screen shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, JsObject)]
pub struct ModelsState {
    /// The context-size preset Cursor preselects for local models.
    pub default_context: backend::ContextPreset,
}

/// Model picker settings shared with the local loop.
///
/// Create one and keep it for the app's lifetime: it owns the settings the
/// catalog handlers read.
#[class]
pub struct Models {
    settings: Arc<backend::catalog::CatalogSettings>,
}

impl std::fmt::Debug for Models {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Models")
            .field("default_context", &self.settings.default_context())
            .finish()
    }
}

#[class]
impl Models {
    /// Opens the picker settings the catalog handlers already read.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            settings: backend::catalog::shared_settings()?,
        })
    }

    /// The saved preset.
    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "the #[class] binding is async-only; a sync member would change the generated TSX type"
    )]
    pub async fn snapshot(this: Instance<Self>) -> ModelsState {
        this.with(|models| ModelsState {
            default_context: models.settings.default_context(),
        })
    }

    /// Remembers the preset Cursor preselects. The catalog handlers read the
    /// same instance, so the picker changes without restarting the backend.
    pub async fn set_default_context(
        this: Instance<Self>,
        preset: backend::ContextPreset,
    ) -> Result<ModelsState, Error> {
        let settings = this.with(|models| Arc::clone(&models.settings));
        let worker = Arc::clone(&settings);
        blocking(move || worker.set_default_context(preset))
            .await
            .map_err(|error| Error::Runtime(format!("model settings task failed: {error}")))??;
        Ok(ModelsState {
            default_context: settings.default_context(),
        })
    }
}

/// Desktop shell settings shared with TSX.
#[derive(Debug, Clone, Copy, PartialEq, Eq, JsObject)]
pub struct DesktopState {
    /// The saved choice; this setting has no effect on other platforms.
    pub show_dock_icon: bool,
    /// Whether the app starts hidden in the tray without showing the main window.
    pub silent_start: bool,
}

impl From<&desktop::DesktopSettings> for DesktopState {
    fn from(settings: &desktop::DesktopSettings) -> Self {
        Self {
            show_dock_icon: settings.dock_icon().is_visible(),
            silent_start: settings.launch_mode().is_silent(),
        }
    }
}

struct DesktopInner {
    settings: parking_lot::Mutex<desktop::DesktopSettings>,
    window_presence: parking_lot::Mutex<WindowPresence>,
    /// The Dock policy last applied to `AppKit` (or assumed at launch);
    /// avoids redundant main-thread calls when the effective policy is unchanged.
    dock_applied: parking_lot::Mutex<Option<desktop::DockIcon>>,
    /// Serializes `AppKit` Dock policy transitions across concurrent calls.
    dock_sync: tokio::sync::Mutex<()>,
    /// The appearance last handed to `AppKit`; `None` before any was. Asking
    /// for the same one again then costs no trip to the main thread.
    applied: parking_lot::Mutex<Option<AppAppearance>>,
}

/// Desktop shell settings. macOS restores and applies the Dock choice at startup.
#[class]
pub struct Desktop {
    inner: Arc<DesktopInner>,
}

impl std::fmt::Debug for Desktop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Locks are deliberately not taken: a Debug call must not block on or
        // re-enter the settings the UI is using.
        f.debug_struct("Desktop").finish_non_exhaustive()
    }
}

#[class]
impl Desktop {
    /// Restores the desktop shell's saved settings.
    pub fn new() -> Result<Self, Error> {
        let settings = desktop::DesktopSettings::managed()?;
        let initial_presence = WindowPresence::at_launch(settings.launch_mode());
        Ok(Self {
            inner: Arc::new(DesktopInner {
                settings: parking_lot::Mutex::new(settings),
                window_presence: parking_lot::Mutex::new(initial_presence),
                dock_applied: parking_lot::Mutex::new(None),
                dock_sync: tokio::sync::Mutex::new(()),
                applied: parking_lot::Mutex::new(None),
            }),
        })
    }

    /// Reads the saved shell settings without changing `AppKit`.
    ///
    /// Async because the generated TSX binding groups every member of a class
    /// the same way; there is nothing to await.
    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "the #[class] binding is async-only; a sync member would change the generated TSX type"
    )]
    pub async fn snapshot(this: Instance<Self>) -> DesktopState {
        this.with(|desktop| DesktopState::from(&*desktop.inner.settings.lock()))
    }

    /// Applies the restored Dock setting after the native window is mounted.
    pub async fn restore(this: Instance<Self>) {
        let inner = this.with(|desktop| Arc::clone(&desktop.inner));
        let _sync = inner.dock_sync.lock().await;
        let preference = inner.settings.lock().dock_icon();
        let presence = *inner.window_presence.lock();
        let effective = presence.dock_icon(preference);
        if effective == desktop::DockIcon::Hidden {
            match desktop::set_dock_icon(effective).await {
                Ok(()) => *inner.dock_applied.lock() = Some(effective),
                Err(error) => tracing::warn!(%error, "could not restore the Dock icon setting"),
            }
        } else {
            *inner.dock_applied.lock() = Some(effective);
        }
    }

    /// Shows or hides the Dock icon and remembers the choice across launches.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the native boundary takes the switch's boolean directly"
    )]
    pub async fn set_dock_icon_visible(
        this: Instance<Self>,
        visible: bool,
    ) -> Result<DesktopState, Error> {
        let requested = if visible {
            desktop::DockIcon::Visible
        } else {
            desktop::DockIcon::Hidden
        };
        let inner = this.with(|desktop| Arc::clone(&desktop.inner));
        let _sync = inner.dock_sync.lock().await;
        let previous = inner.settings.lock().dock_icon();
        let presence = *inner.window_presence.lock();
        let effective = presence.dock_icon(requested);
        let previous_applied = *inner.dock_applied.lock();
        let changed = previous_applied != Some(effective);
        if changed {
            desktop::set_dock_icon(effective).await?;
        }
        let saved = {
            let mut settings = inner.settings.lock();
            settings
                .set_dock_icon(requested)
                .map(|()| DesktopState::from(&*settings))
        };
        match saved {
            Ok(state) => {
                *inner.dock_applied.lock() = Some(effective);
                Ok(state)
            }
            Err(error) => {
                // `AppKit` already accepted the change; put the previous state back
                // rather than leaving the window out of sync with the file.
                if changed {
                    let rollback_target =
                        previous_applied.unwrap_or_else(|| presence.dock_icon(previous));
                    if let Err(rollback) = desktop::set_dock_icon(rollback_target).await {
                        tracing::error!(%rollback, "could not roll back the Dock icon setting");
                    }
                }
                Err(error)
            }
        }
    }

    /// Saves whether the app starts hidden in the system tray without showing
    /// the main window. Takes effect on the next launch.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the native boundary takes the switch's boolean directly"
    )]
    pub async fn set_silent_start(
        this: Instance<Self>,
        enabled: bool,
    ) -> Result<DesktopState, Error> {
        let inner = this.with(|desktop| Arc::clone(&desktop.inner));
        let _sync = inner.dock_sync.lock().await;
        let mut settings = inner.settings.lock();
        let launch_mode = if enabled {
            desktop::LaunchMode::Silent
        } else {
            desktop::LaunchMode::Normal
        };
        settings.set_launch_mode(launch_mode)?;
        Ok(DesktopState::from(&*settings))
    }

    /// Updates whether any window is open so macOS hides the Dock icon when
    /// the last window closes to the tray and restores it on reopen.
    pub async fn set_window_presence(
        this: Instance<Self>,
        presence: WindowPresence,
    ) -> Result<(), Error> {
        let inner = this.with(|desktop| {
            *desktop.inner.window_presence.lock() = presence;
            Arc::clone(&desktop.inner)
        });
        let _sync = inner.dock_sync.lock().await;
        let latest = *inner.window_presence.lock();
        let preference = inner.settings.lock().dock_icon();
        let effective = latest.dock_icon(preference);
        if *inner.dock_applied.lock() == Some(effective) {
            return Ok(());
        }
        desktop::set_dock_icon(effective).await?;
        *inner.dock_applied.lock() = Some(effective);
        Ok(())
    }

    /// Applies the app's appearance to the title bar the platform draws.
    ///
    /// The screens call `setColorScheme` themselves, which NSH applies to its
    /// views; the title bar above them is the platform's and follows this.
    /// The choice itself lives in TSX storage, so nothing is saved here; a
    /// repeat of the choice already applied changes nothing.
    pub async fn set_appearance(
        this: Instance<Self>,
        appearance: AppAppearance,
    ) -> Result<(), Error> {
        let inner = this.with(|desktop| Arc::clone(&desktop.inner));
        if *inner.applied.lock() == Some(appearance) {
            return Ok(());
        }
        desktop::set_app_appearance(appearance).await?;
        *inner.applied.lock() = Some(appearance);
        Ok(())
    }
}

/// Whether the system trusts the local CA.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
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

impl From<HarnessCa> for CaState {
    fn from(value: HarnessCa) -> Self {
        match value {
            HarnessCa::Missing => Self::Missing,
            HarnessCa::Untrusted => Self::Untrusted,
            HarnessCa::Ready => Self::Ready,
            HarnessCa::Invalid => Self::Invalid,
        }
    }
}

/// How much of takeover is working right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub enum IntegrationState {
    Disabled,
    Enabled,
    /// The proxy and Cursor's settings disagree: one of them is stale.
    Degraded,
}

impl From<HarnessIntegration> for IntegrationState {
    fn from(value: HarnessIntegration) -> Self {
        match value {
            HarnessIntegration::Disabled => Self::Disabled,
            HarnessIntegration::Enabled => Self::Enabled,
            HarnessIntegration::Degraded => Self::Degraded,
        }
    }
}

impl From<HarnessStatus> for HarnessState {
    fn from(value: HarnessStatus) -> Self {
        Self {
            platform: value.platform,
            ca: value.ca.into(),
            integration: value.integration.into(),
            settings_applied: value.settings_applied,
            proxy_url: value.proxy_url,
            proxy_port: value.proxy_port,
            preferred_proxy_port: value.preferred_proxy_port,
            data_dir: value.data_dir,
            ca_install_command: value.ca_install_command,
        }
    }
}

/// The takeover state a screen shows.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct HarnessState {
    /// The OS, as Rust names it (`"macos"`, `"windows"`, `"linux"`).
    pub platform: String,
    /// Whether the system trusts the local CA.
    pub ca: CaState,
    /// Whether Cursor is actually routed through this app.
    pub integration: IntegrationState,
    /// Whether Cursor's settings hold exactly this app's proxy.
    pub settings_applied: bool,
    /// The proxy Cursor should use, present only while it runs.
    pub proxy_url: Option<String>,
    /// The port the proxy bound.
    pub proxy_port: Option<u16>,
    /// The port the user chose in system settings. `0` asks the OS to pick;
    /// `null` means no choice was saved, so the last bound port is reused.
    pub preferred_proxy_port: Option<u16>,
    /// Where this app keeps its own files (`harness.json`, `ca/`, plugins).
    pub data_dir: String,
    /// The command that trusts the CA; the app cannot run it (it needs sudo).
    pub ca_install_command: Option<String>,
}

/// Cursor takeover: points Cursor at the local proxy, signs the certificates it
/// accepts, and signs it in to a local account.
///
/// Create one and keep it for the app's lifetime: it owns the proxy task.
#[class]
pub struct Harness {
    inner: Arc<CursorHarness>,
    backend: watch::Receiver<Option<String>>,
}

impl std::fmt::Debug for Harness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `CursorHarness` already redacts its own state; the backend address is a
        // small non-secret value and is what makes this object identifiable.
        f.debug_struct("Harness")
            .field("inner", &self.inner)
            .field("backend", &self.backend.borrow().clone())
            .finish()
    }
}

// A class: `new Harness()`, `await harness.status()`, `await harness.setEnabled(true)`.
#[class]
impl Harness {
    /// Restores the proxy port and the on/off intent of the previous run.
    pub fn new() -> Result<Self, HarnessError> {
        let paths = HarnessPaths::managed()?;
        #[cfg(feature = "cursor-capture")]
        let inner = CursorHarness::with_capture(
            paths,
            harness::ProxyCapture {
                recorder: cursor_capture::Recorder::new(shared_exchange_store()),
                enabled: shared_capture_enabled(),
            },
        );
        #[cfg(not(feature = "cursor-capture"))]
        let inner = CursorHarness::new(paths);
        Ok(Self {
            inner: Arc::new(inner),
            backend: backend_addr(),
        })
    }

    /// The current state. Also heals a takeover whose proxy went away.
    pub async fn status(this: Instance<Self>) -> Result<HarnessState, HarnessError> {
        let (harness, mut backend) =
            this.with(|harness| (Arc::clone(&harness.inner), harness.backend.clone()));
        attach_backend(&harness, &mut backend).await?;
        Ok(harness.status().await.into())
    }

    /// Turns takeover on or off. Enabling fails, without touching Cursor, when
    /// the CA is not trusted yet; check `ca` in the status first.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the switch maps 1:1 to a TSX boolean; an enum would only move the translation to the screen"
    )]
    pub async fn set_enabled(
        this: Instance<Self>,
        enabled: bool,
    ) -> Result<HarnessState, HarnessError> {
        let (harness, mut backend) =
            this.with(|harness| (Arc::clone(&harness.inner), harness.backend.clone()));
        attach_backend(&harness, &mut backend).await?;
        harness.set_takeover(enabled.into()).await.map(Into::into)
    }

    /// Connects the local service after it starts listening. Existing takeover
    /// starts routing locally and receives its local account at the same time.
    pub async fn set_backend_addr(this: Instance<Self>, addr: String) -> Result<(), HarnessError> {
        let addr = addr.parse().map_err(|error| {
            HarnessError::Config(format!("invalid local backend address: {error}"))
        })?;
        this.with(|harness| Arc::clone(&harness.inner))
            .set_backend_addr(addr, backend::provides)
            .await
    }

    /// Generates the CA when it is missing. Trusting it is the user's step:
    /// copy `caInstallCommand` into a terminal.
    pub async fn initialize_ca(this: Instance<Self>) -> Result<HarnessState, HarnessError> {
        let harness = this.with(|harness| Arc::clone(&harness.inner));
        let worker = Arc::clone(&harness);
        blocking(move || worker.initialize_ca())
            .await
            .map_err(|error| {
                HarnessError::Process(format!("CA initialization task failed: {error}"))
            })??;
        Ok(harness.status().await.into())
    }

    /// Remembers the port takeover should bind; `0` lets the OS pick and `null`
    /// clears the choice. Takes effect the next time takeover starts.
    pub async fn set_preferred_port(
        this: Instance<Self>,
        port: Option<u16>,
    ) -> Result<HarnessState, HarnessError> {
        this.with(|harness| Arc::clone(&harness.inner))
            .set_preferred_port(port)
            .await
            .map(Into::into)
    }

    /// Drops the proxy a crashed run left in Cursor's settings. `true` when it
    /// removed something.
    pub async fn cleanup_stale_settings(this: Instance<Self>) -> Result<bool, HarnessError> {
        this.with(|harness| Arc::clone(&harness.inner))
            .cleanup_stale_settings()
            .await
    }

    /// Quits Cursor so a freshly written proxy setting applies at once. `false`
    /// when Cursor was not running.
    pub async fn quit_cursor() -> Result<bool, HarnessError> {
        harness::quit_cursor().await
    }

    /// Whether outbound Cursor API traffic is being recorded.
    #[cfg(feature = "cursor-capture")]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "nsh class methods take Instance by value, same as the rest of this impl"
    )]
    pub fn capture_enabled(this: Instance<Self>) -> bool {
        this.with(|harness| harness.inner.capture_enabled())
    }

    /// Turns capture on or off and persists the choice. The running proxy
    /// picks up the new value without a restart.
    #[cfg(feature = "cursor-capture")]
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the switch maps 1:1 to a TSX boolean; an enum would only move the translation to the screen"
    )]
    pub async fn set_capture_enabled(
        this: Instance<Self>,
        enabled: bool,
    ) -> Result<(), HarnessError> {
        let harness = this.with(|harness| Arc::clone(&harness.inner));
        let _ = harness.set_capture_enabled(enabled).await?;
        Ok(())
    }

    /// The debug UI, on the same port as the local backend, when that backend
    /// is listening.
    #[cfg(feature = "cursor-capture")]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "nsh class methods take Instance by value, same as the rest of this impl"
    )]
    pub fn debugger_url(this: Instance<Self>) -> Option<String> {
        this.with(|harness| {
            harness
                .backend
                .borrow()
                .as_ref()
                .map(|addr| format!("http://{addr}{}/", cursor_capture::DEBUG_BASE_PATH))
        })
    }

    /// Drops every recorded exchange. Turning capture off does not do this.
    #[cfg(feature = "cursor-capture")]
    pub async fn clear_captures(this: Instance<Self>) -> Result<(), HarnessError> {
        drop(this);
        blocking(|| {
            shared_exchange_store().clear().map_err(|error| {
                HarnessError::Process(format!("cannot clear captured exchanges: {error}"))
            })
        })
        .await
        .map_err(|error| HarnessError::Process(format!("clear captures task failed: {error}")))?
    }
}

/// Text a plugin localizes: one string for every language, or the string per
/// language tag (`{ "en-US": "Gateways", "zh-CN": "网关" }`). The screen picks
/// the tag the app shows; Rust leaves the map as the plugin wrote it.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalizedText(pub JsonValue);

impl From<JsonValue> for LocalizedText {
    fn from(value: JsonValue) -> Self {
        Self(value)
    }
}

impl JsValue for LocalizedText {
    fn ts_type(types: &mut TsTypes) -> String {
        types.declare("LocalizedText", |_| {
            "/** A string, or that string per language tag (`{ \"en-US\": \"Gateways\", \"zh-CN\": \"网关\" }`). */\nexport type LocalizedText = string | { [locale: string]: string };".to_owned()
        })
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        JsonValue::from_js(value).map(Self)
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        self.0.to_js(host)
    }
}

fn resource_status(state: &HostResourceState) -> ResourceStatus {
    match state {
        HostResourceState::Ready => ResourceStatus::Ready,
        HostResourceState::Cooling { .. } => ResourceStatus::Cooling,
        HostResourceState::Invalid { .. } => ResourceStatus::Invalid,
    }
}

fn resource_message(state: &HostResourceState) -> Option<String> {
    match state {
        HostResourceState::Ready => None,
        HostResourceState::Cooling { message, .. } | HostResourceState::Invalid { message } => {
            message.clone()
        }
    }
}

impl From<HostSnapshot> for PluginSnapshot {
    fn from(value: HostSnapshot) -> Self {
        Self {
            runtime_ready: value.runtime_ready,
            runtime_error: value.runtime_error,
            plugins: value.plugins.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<HostPlugin> for PluginInfo {
    fn from(value: HostPlugin) -> Self {
        Self {
            id: value.id,
            name: value.name,
            version: value.version,
            author: value.author,
            icon: value.icon,
            origin: Some(value.origin.as_str().to_owned()),
            unverified: value.unverified.then_some(true),
            bundled_update_version: value.bundled_update_version,
            views: Some(value.views.into_iter().map(Into::into).collect()),
            actions: Some(value.actions.into_iter().map(Into::into).collect()),
            runtime_ready: value.runtime_ready,
            runtime_error: value.runtime_error,
            active_tasks: Some(saturating::u32_from_usize(value.active_tasks)),
            providers: value.providers.into_iter().map(Into::into).collect(),
            resources: value.resources.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<HostProvider> for PluginProvider {
    fn from(value: HostProvider) -> Self {
        Self {
            id: value.id,
            plugin_id: value.plugin_id,
            display_name: LocalizedText(value.display_name),
            description: LocalizedText(value.description),
            provider_type: value.provider_type,
            resource_type: value.resource_type,
            catalog: value.catalog.to_string(),
            configured: value.configured,
            catalog_error: value.catalog_error,
            models: value.models.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<HostModel> for PluginModel {
    fn from(value: HostModel) -> Self {
        Self {
            id: value.id,
            plugin_id: value.plugin_id,
            plugin_name: value.plugin_name,
            provider_id: value.provider_id,
            model_id: value.model_id,
            display_name: value.display_name,
            description: value.description,
            max_output_tokens: value.max_output_tokens,
        }
    }
}

impl From<HostResource> for PluginResource {
    fn from(value: HostResource) -> Self {
        Self {
            resource_type: value.resource_type,
            display_name: LocalizedText(value.display_name),
            storage_error: value.storage_error,
            add: value.add.into_iter().map(Into::into).collect(),
            resources: value.resources.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<plugins::AddMethodDefinition> for PluginAddMethod {
    fn from(value: plugins::AddMethodDefinition) -> Self {
        Self {
            id: value.id,
            display_name: LocalizedText(value.display_name),
            fields: value.fields.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<plugins::FormFieldDefinition> for PluginFormField {
    fn from(value: plugins::FormFieldDefinition) -> Self {
        Self {
            id: value.id,
            label: LocalizedText(value.label),
            field_type: value.field_type.as_str().to_owned(),
            required: value.required,
            placeholder: LocalizedText(value.placeholder),
        }
    }
}

impl From<HostResourceView> for PluginResourceView {
    fn from(value: HostResourceView) -> Self {
        Self {
            id: value.id,
            status: resource_status(&value.state),
            message: resource_message(&value.state),
            display_name: value.display_name,
            description: LocalizedText(value.description),
        }
    }
}

impl From<HostView> for PluginViewDecl {
    fn from(value: HostView) -> Self {
        Self {
            id: value.id,
            display_name: LocalizedText(value.display_name),
        }
    }
}

impl From<HostAction> for PluginActionDecl {
    fn from(value: HostAction) -> Self {
        let (target_type, target_id) = match value.target {
            HostActionTarget::View { view } => ("view".to_owned(), view),
            HostActionTarget::Command { method } => ("command".to_owned(), method),
        };
        Self {
            id: value.id,
            placement: value.placement.as_str().to_owned(),
            display_name: LocalizedText(value.display_name),
            visible: value.visible,
            enabled: value.enabled,
            target_type,
            target_id,
        }
    }
}

impl From<HostCommandResult> for PluginCommandResult {
    fn from(value: HostCommandResult) -> Self {
        Self {
            notice: value.notice.map(|notice| PluginNotice {
                level: notice.level.as_str().to_owned(),
                message: LocalizedText(notice.message),
            }),
        }
    }
}

impl From<HostPermissionFingerprint> for PluginPermissionFingerprint {
    fn from(value: HostPermissionFingerprint) -> Self {
        Self {
            network: value.network.into_iter().collect(),
            methods: value.methods.into_iter().collect(),
            resource_origin: value.resource_origin,
            digest: value.digest,
        }
    }
}

impl From<HostPermissionDiff> for PluginPermissionDiff {
    fn from(value: HostPermissionDiff) -> Self {
        let kind = match value.kind {
            HostPermissionChangeKind::Unchanged => "unchanged",
            HostPermissionChangeKind::Expanded => "expanded",
            HostPermissionChangeKind::Narrowed => "narrowed",
        }
        .to_owned();
        Self {
            kind,
            added_network: value.added_network,
            removed_network: value.removed_network,
            added_methods: value.added_methods,
            removed_methods: value.removed_methods,
            resource_origin_changed: value.resource_origin_changed,
        }
    }
}

impl From<HostPackagePreview> for PluginPackagePreview {
    fn from(value: HostPackagePreview) -> Self {
        Self {
            id: value.manifest.id,
            name: value.manifest.name,
            version: value.manifest.version,
            author: value.manifest.author,
            is_update: value.is_update,
            has_retained_data: Some(value.has_retained_data),
            fingerprint: value.fingerprint.into(),
            diff: value.diff.map(Into::into),
            archive_sha256: value.archive_sha256,
        }
    }
}

/// A plugin runtime snapshot the settings page shows.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginSnapshot {
    /// Whether the isolated plugin VM initialized successfully.
    pub runtime_ready: bool,
    /// Why the runtime is unavailable, when it is.
    pub runtime_error: Option<String>,
    /// Installed plugins, including Magpie.
    pub plugins: Vec<PluginInfo>,
}

/// One plugin as the settings page shows it.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginInfo {
    /// Stable plugin id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Plugin version.
    pub version: String,
    /// Optional author.
    pub author: Option<String>,
    /// Data URL of the plugin icon.
    pub icon: String,
    /// Package origin (`"bundled"` or `"user_installed"`).
    pub origin: Option<String>,
    /// True when a bundled plugin failed integrity verification and was downgraded.
    pub unverified: Option<bool>,
    /// Newer bundled version waiting for explicit user-confirmed update.
    pub bundled_update_version: Option<String>,
    /// Views declared by this plugin.
    pub views: Option<Vec<PluginViewDecl>>,
    /// Card buttons and menu items declared by this plugin.
    pub actions: Option<Vec<PluginActionDecl>>,
    /// Whether this plugin's worker can run.
    pub runtime_ready: bool,
    /// Why this plugin cannot run, when it cannot.
    pub runtime_error: Option<String>,
    /// Number of running worker invocations on this plugin right now.
    pub active_tasks: Option<u32>,
    /// Providers the plugin exposes.
    pub providers: Vec<PluginProvider>,
    /// Resource types the plugin exposes.
    pub resources: Vec<PluginResource>,
}

/// A provider that can list models.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginProvider {
    /// Provider id inside the plugin.
    pub id: String,
    /// Owning plugin id.
    pub plugin_id: String,
    /// Localized display name.
    pub display_name: LocalizedText,
    /// Localized description.
    pub description: LocalizedText,
    /// Product identity, such as `"magpie"`.
    pub provider_type: String,
    /// Resource type this provider consumes, when any.
    pub resource_type: Option<String>,
    /// `"live"` or `"snapshot"`.
    pub catalog: String,
    /// Whether a resource is present so models can be listed.
    pub configured: bool,
    /// Last catalog refresh error, if any.
    pub catalog_error: Option<String>,
    /// Models currently known for this provider.
    pub models: Vec<PluginModel>,
}

/// One model from a plugin catalog.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginModel {
    /// Stable plugin model id.
    pub id: String,
    /// Owning plugin id.
    pub plugin_id: String,
    /// Plugin display name.
    pub plugin_name: String,
    /// Provider id.
    pub provider_id: String,
    /// Upstream or live-bound model id.
    pub model_id: String,
    /// User-facing name.
    pub display_name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Optional max output tokens.
    pub max_output_tokens: Option<u64>,
}

/// A resource type a plugin can persist.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginResource {
    /// Resource type, such as `"gateway"`.
    pub resource_type: String,
    /// Localized type name.
    pub display_name: LocalizedText,
    /// Form methods that add a resource.
    pub add: Vec<PluginAddMethod>,
    /// Why saved resources could not be read, when storage is degraded.
    pub storage_error: Option<String>,
    /// Saved resources of this type.
    pub resources: Vec<PluginResourceView>,
}

/// A form that creates a plugin resource.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginAddMethod {
    /// Method id.
    pub id: String,
    /// Localized method name.
    pub display_name: LocalizedText,
    /// Fields the host draws.
    pub fields: Vec<PluginFormField>,
}

/// One field of a plugin form.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginFormField {
    /// Field id submitted to the plugin.
    pub id: String,
    /// Localized label.
    pub label: LocalizedText,
    /// `"url"`, `"secret"` or `"text"`.
    pub field_type: String,
    /// Whether the field is required.
    pub required: bool,
    /// Localized placeholder.
    pub placeholder: LocalizedText,
}

/// Whether a saved resource is usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub enum ResourceStatus {
    Ready,
    Cooling,
    Invalid,
}

/// A saved resource as the UI may show it. Credentials never appear here.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginResourceView {
    /// Host-assigned resource id.
    pub id: String,
    /// Current usability.
    pub status: ResourceStatus,
    /// Optional status message.
    pub message: Option<String>,
    /// User-facing name, such as a gateway origin.
    pub display_name: String,
    /// Optional description.
    pub description: LocalizedText,
}

/// One view entry declared in a plugin manifest.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginViewDecl {
    pub id: String,
    pub display_name: LocalizedText,
}

/// One card action or menu item declared in a plugin manifest.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginActionDecl {
    pub id: String,
    /// `"action"` or `"menu"`.
    pub placement: String,
    pub display_name: LocalizedText,
    pub visible: bool,
    pub enabled: bool,
    /// `"command"` or `"view"`.
    pub target_type: String,
    pub target_id: String,
}

/// Structured toast/banner notice returned by a plugin command.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginNotice {
    /// `"info"`, `"success"`, `"warning"`, or `"error"`.
    pub level: String,
    pub message: LocalizedText,
}

/// Result of running a declared plugin command method.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginCommandResult {
    pub notice: Option<PluginNotice>,
}

/// Normalized permission fingerprint computed from a `.byokplugin` manifest.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginPermissionFingerprint {
    pub network: Vec<String>,
    pub methods: Vec<String>,
    pub resource_origin: bool,
    pub digest: String,
}

/// Permission diff shown on in-place update confirmation.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginPermissionDiff {
    /// `"unchanged"`, `"expanded"`, or `"narrowed"`.
    pub kind: String,
    pub added_network: Vec<String>,
    pub removed_network: Vec<String>,
    pub added_methods: Vec<String>,
    pub removed_methods: Vec<String>,
    pub resource_origin_changed: Option<bool>,
}

/// Validated metadata and permission summary before installing a `.byokplugin`.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct PluginPackagePreview {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: Option<String>,
    pub is_update: bool,
    pub has_retained_data: Option<bool>,
    pub fingerprint: PluginPermissionFingerprint,
    pub diff: Option<PluginPermissionDiff>,
    pub archive_sha256: String,
}

/// Plugin catalog and Magpie gateway configuration.
///
/// Create one and keep it for the app's lifetime: it owns plugin workers.
#[class]
pub struct Plugins {
    inner: Arc<PluginHost>,
}

impl std::fmt::Debug for Plugins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `PluginHost` holds worker processes and their mutable state; naming the
        // object is enough to identify it in a log without walking that state.
        f.debug_struct("Plugins").finish_non_exhaustive()
    }
}

#[class]
impl Plugins {
    /// Restores embedded plugins and initializes their isolated VMs.
    pub fn new() -> Result<Self, plugins::Error> {
        let inner = shared_plugin_host()?;
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    /// The current plugin snapshot, including Magpie models when a gateway exists.
    pub async fn snapshot(this: Instance<Self>) -> Result<PluginSnapshot, plugins::Error> {
        let inner = this.with(|plugins| Arc::clone(&plugins.inner));
        if let Ok(provider_store) = providers::shared_store() {
            start_backend((*inner).clone(), provider_store);
        }
        Ok(inner.snapshot().await.into())
    }

    /// Previews a local `.byokplugin` archive and computes its permission fingerprint and diff.
    pub async fn preview_package(
        this: Instance<Self>,
        archive_path: String,
    ) -> Result<PluginPackagePreview, plugins::Error> {
        let host = this.with(|plugins| Arc::clone(&plugins.inner));
        host.preview_package(std::path::Path::new(&archive_path))
            .await
            .map(Into::into)
    }

    /// Installs or updates a plugin from a local `.byokplugin` archive path.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the native boundary takes the retained-data restore choice directly"
    )]
    pub async fn install_package(
        this: Instance<Self>,
        archive_path: String,
        restore_retained: bool,
        expected_sha256: Option<String>,
    ) -> Result<PluginSnapshot, plugins::Error> {
        let host = this.with(|plugins| Arc::clone(&plugins.inner));
        let restore = if restore_retained {
            plugins::RestoreRetained::Restore
        } else {
            plugins::RestoreRetained::Discard
        };
        host.install_package(
            std::path::Path::new(&archive_path),
            restore,
            expected_sha256,
        )
        .await?;
        Ok(host.snapshot().await.into())
    }

    /// Starts an isolated declarative UI VM session for one plugin view and returns its `sessionId`.
    pub async fn open_view(
        this: Instance<Self>,
        plugin_id: String,
        view_id: String,
        appearance: String,
        locale: String,
    ) -> Result<String, plugins::Error> {
        let host = this.with(|plugins| Arc::clone(&plugins.inner));
        host.open_view(&plugin_id, &view_id, &appearance, &locale)
            .await
    }

    /// Waits for and returns the next batch of validated JSON UI frames for `session_id`
    /// (`[]` once closed).
    pub async fn poll_view(
        this: Instance<Self>,
        session_id: String,
    ) -> Result<Vec<String>, plugins::Error> {
        let host = this.with(|plugins| Arc::clone(&plugins.inner));
        Ok(host.poll_view(&session_id).await)
    }

    /// Dispatches one UI event back into the plugin's UI VM (stale `rev` dropped cleanly).
    ///
    /// `handler_id` is the SDK token echoed from `ViewNode.events`, not a host event name.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "nsh #[methods] receives owned Instance and String arguments from JS"
    )]
    pub fn dispatch_view_event(
        this: Instance<Self>,
        session_id: String,
        rev: u32,
        node_id: String,
        handler_id: String,
        data_json: Option<String>,
    ) -> Result<(), plugins::Error> {
        let data: serde_json::Value = match data_json {
            Some(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)?,
            _ => serde_json::json!({}),
        };
        let host = this.with(|plugins| Arc::clone(&plugins.inner));
        host.dispatch_view_event(&session_id, u64::from(rev), &node_id, &handler_id, &data);
        Ok(())
    }

    /// Requests a full `ui.render` resync for an active declarative UI VM session.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "nsh #[methods] receives owned Instance and String arguments from JS"
    )]
    pub fn request_view_resync(this: Instance<Self>, session_id: String) {
        let host = this.with(|plugins| Arc::clone(&plugins.inner));
        host.request_view_resync(&session_id);
    }

    /// Notifies a live plugin view VM of appearance or locale changes.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "nsh #[methods] receives owned Instance and String arguments from JS"
    )]
    pub fn set_view_env(
        this: Instance<Self>,
        session_id: String,
        appearance: String,
        locale: String,
    ) {
        let host = this.with(|plugins| Arc::clone(&plugins.inner));
        host.set_view_env(&session_id, &appearance, &locale);
    }

    /// Closes an active declarative UI VM session.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "nsh #[methods] receives owned Instance and String arguments from JS"
    )]
    pub fn close_view(this: Instance<Self>, session_id: String) {
        let host = this.with(|plugins| Arc::clone(&plugins.inner));
        host.close_view(&session_id);
    }

    /// Applies the app's newer bundled version for an installed bundled plugin.
    pub async fn update_bundled_plugin(
        this: Instance<Self>,
        plugin_id: String,
    ) -> Result<PluginSnapshot, plugins::Error> {
        let host = this.with(|plugins| Arc::clone(&plugins.inner));
        host.update_bundled_plugin(&plugin_id).await?;
        Ok(host.snapshot().await.into())
    }

    /// Uninstalls a plugin package and optionally removes its saved data.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the native boundary takes the uninstall confirmation option directly"
    )]
    pub async fn uninstall_plugin(
        this: Instance<Self>,
        plugin_id: String,
        remove_data: bool,
    ) -> Result<PluginSnapshot, plugins::Error> {
        let host = this.with(|plugins| Arc::clone(&plugins.inner));
        let data = if remove_data {
            plugins::UninstallData::Remove
        } else {
            plugins::UninstallData::Keep
        };
        host.uninstall_plugin(&plugin_id, data).await?;
        Ok(host.snapshot().await.into())
    }

    /// Invokes one declared plugin card/view command method with host validation.
    pub async fn invoke_command(
        this: Instance<Self>,
        plugin_id: String,
        method_id: String,
        params_json: Option<String>,
    ) -> Result<PluginCommandResult, plugins::Error> {
        let params: serde_json::Value = match params_json {
            Some(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)?,
            _ => serde_json::json!({}),
        };
        let host = this.with(|plugins| Arc::clone(&plugins.inner));
        host.invoke_command(&plugin_id, &method_id, params)
            .await
            .map(Into::into)
    }
}

/// Whether a recorded call is still running or has finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub enum CallStatusView {
    /// Accepted, waiting for the provider's first byte.
    Running,
    /// The provider finished the stream normally.
    Completed,
    /// The provider or the request failed.
    Error,
    /// The client dropped the stream before it finished.
    Cancelled,
}

impl From<CallStatus> for CallStatusView {
    fn from(value: CallStatus) -> Self {
        match value {
            CallStatus::Running => Self::Running,
            CallStatus::Completed => Self::Completed,
            CallStatus::Error => Self::Error,
            CallStatus::Cancelled => Self::Cancelled,
        }
    }
}

/// One recorded Magpie model call.
#[derive(Debug, Clone, PartialEq, JsObject)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "these are independent SQLite flags mirrored to TSX, not a mode switch"
)]
pub struct CallRecord {
    /// Invocation id from Cursor.
    pub call_id: String,
    /// Owning local run id.
    pub run_id: String,
    /// Cursor conversation id.
    pub conversation_id: String,
    /// Provider call index inside the run.
    pub provider_call_index: i64,
    /// Stable plugin model id.
    pub model_hash: Option<String>,
    /// Provider family, such as `"plugin"`.
    pub provider_type: String,
    /// Plugin URL used for attribution.
    pub provider_url: String,
    /// Request family, such as `"plugin"`.
    pub request_type: String,
    /// Plugin URL used for the request.
    pub request_url: String,
    /// Upstream model id.
    pub model_id: String,
    /// Name shown in the picker.
    pub display_name: String,
    /// Effective reasoning effort.
    pub reasoning_effort: Option<String>,
    /// Whether the call asked for fast latency.
    pub fast: bool,
    /// Where the call is in its lifecycle.
    pub status: CallStatusView,
    /// Provider finish reason, when completed.
    pub finish_reason: Option<String>,
    /// When the call row was created.
    pub created_at_ms: i64,
    /// When the request started.
    pub request_started_at_ms: Option<i64>,
    /// When response headers arrived.
    pub response_headers_at_ms: Option<i64>,
    /// When the first response event arrived.
    pub first_event_at_ms: Option<i64>,
    /// When the first non-empty text arrived.
    pub first_text_at_ms: Option<i64>,
    /// When the first valid response event arrived.
    pub first_valid_response_at_ms: Option<i64>,
    /// When the call reached a terminal status.
    pub finished_at_ms: Option<i64>,
    /// Queue time before the request started.
    pub queue_ms: Option<i64>,
    /// Time to the upstream HTTP response headers.
    pub response_headers_ms: Option<i64>,
    /// Time to first text.
    pub ttft_ms: Option<i64>,
    /// Time to first valid response.
    pub ttfr_ms: Option<i64>,
    /// Total duration.
    pub duration_ms: Option<i64>,
    /// Input tokens.
    pub input_tokens: Option<i64>,
    /// Output tokens.
    pub output_tokens: Option<i64>,
    /// Total tokens.
    pub total_tokens: Option<i64>,
    /// Cache-read tokens.
    pub cache_read_tokens: Option<i64>,
    /// Cache-write tokens.
    pub cache_write_tokens: Option<i64>,
    /// Reasoning tokens.
    pub reasoning_tokens: Option<i64>,
    /// Message count in the projected history.
    pub message_count: i64,
    /// Tool count in the projected prompt.
    pub tool_count: i64,
    /// Request body bytes.
    pub request_bytes: Option<i64>,
    /// Response bytes, including non-detailed metrics.
    pub response_bytes: i64,
    /// Raw network response chunk count.
    pub response_chunk_count: i64,
    /// HTTP status of the first plugin network request.
    pub http_status: Option<i64>,
    /// Error kind, when failed.
    pub error_kind: Option<String>,
    /// Error message, when failed.
    pub error_message: Option<String>,
    /// Whether this call asked to store request and response payloads.
    pub detailed: bool,
    /// Whether the stored request body was replaced because it exceeded the limit.
    pub request_truncated: bool,
    /// Whether later response chunks were omitted after reaching the storage limit.
    pub response_truncated: bool,
}

/// Counts of stored call records.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct CallStorageInfo {
    /// Number of call summaries.
    pub call_count: i64,
    /// Number of stored request payloads.
    pub request_count: i64,
    /// Number of stored response chunks.
    pub chunk_count: i64,
}

/// Call list, detailed-mode setting, and storage counts.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct CallsSnapshot {
    /// Newest calls first.
    pub calls: Vec<CallRecord>,
    /// Whether new calls store request and response payloads.
    pub detailed: bool,
    /// Storage counts.
    pub storage: CallStorageInfo,
    /// Whether a recent read or write failed.
    pub degraded: bool,
}

/// Stored request headers and body for a detailed call.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct CallRequestRecord {
    /// JSON text of the redacted headers.
    pub headers_json: String,
    /// JSON text of the request body.
    pub body_json: String,
    /// Request body bytes.
    pub byte_count: i64,
}

/// One stored response chunk.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct CallChunkRecord {
    /// Sequence number.
    pub seq: i64,
    /// Offset from request start.
    pub received_offset_ms: i64,
    /// Raw chunk text.
    pub data: String,
    /// Chunk bytes.
    pub byte_count: i64,
}

/// Full call, plus optional request and response payloads.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct CallDetail {
    /// Call summary.
    pub call: CallRecord,
    /// Request payload, present only for detailed calls.
    pub request: Option<CallRequestRecord>,
    /// Response chunks in sequence.
    pub chunks: Vec<CallChunkRecord>,
}

impl From<calls::LlmCallSummary> for CallRecord {
    fn from(value: calls::LlmCallSummary) -> Self {
        Self {
            call_id: value.call_id,
            run_id: value.run_id,
            conversation_id: value.conversation_id,
            provider_call_index: value.provider_call_index,
            model_hash: value.model_hash,
            provider_type: value.provider_type,
            provider_url: value.provider_url,
            request_type: value.request_type,
            request_url: value.request_url,
            model_id: value.model_id,
            display_name: value.display_name,
            reasoning_effort: value.reasoning_effort,
            fast: value.fast,
            status: value.status.into(),
            finish_reason: value.finish_reason,
            created_at_ms: value.created_at_ms,
            request_started_at_ms: value.request_started_at_ms,
            response_headers_at_ms: value.response_headers_at_ms,
            first_event_at_ms: value.first_event_at_ms,
            first_text_at_ms: value.first_text_at_ms,
            first_valid_response_at_ms: value.first_valid_response_at_ms,
            finished_at_ms: value.finished_at_ms,
            queue_ms: value.queue_ms,
            response_headers_ms: value.response_headers_ms,
            ttft_ms: value.ttft_ms,
            ttfr_ms: value.ttfr_ms,
            duration_ms: value.duration_ms,
            input_tokens: value.input_tokens,
            output_tokens: value.output_tokens,
            total_tokens: value.total_tokens,
            cache_read_tokens: value.cache_read_tokens,
            cache_write_tokens: value.cache_write_tokens,
            reasoning_tokens: value.reasoning_tokens,
            message_count: value.message_count,
            tool_count: value.tool_count,
            request_bytes: value.request_bytes,
            response_bytes: value.response_bytes,
            response_chunk_count: value.response_chunk_count,
            http_status: value.http_status,
            error_kind: value.error_kind,
            error_message: value.error_message,
            detailed: value.detailed,
            request_truncated: value.request_truncated,
            response_truncated: value.response_truncated,
        }
    }
}

impl From<calls::CallStorage> for CallStorageInfo {
    fn from(value: calls::CallStorage) -> Self {
        Self {
            call_count: value.call_count,
            request_count: value.request_count,
            chunk_count: value.chunk_count,
        }
    }
}

impl From<calls::CallSnapshot> for CallsSnapshot {
    fn from(value: calls::CallSnapshot) -> Self {
        Self {
            calls: value.calls.into_iter().map(Into::into).collect(),
            detailed: value.detailed,
            storage: value.storage.into(),
            degraded: value.degraded,
        }
    }
}

impl From<calls::LlmCallRequest> for CallRequestRecord {
    fn from(value: calls::LlmCallRequest) -> Self {
        Self {
            headers_json: value.headers.to_string(),
            body_json: value.body.to_string(),
            byte_count: value.byte_count,
        }
    }
}

impl From<calls::LlmCallResponseChunk> for CallChunkRecord {
    fn from(value: calls::LlmCallResponseChunk) -> Self {
        Self {
            seq: value.seq,
            received_offset_ms: value.received_offset_ms,
            data: value.data,
            byte_count: value.byte_count,
        }
    }
}

/// Magpie model-call records.
///
/// Create one and keep it for the app's lifetime: it shares the store with the
/// local loop.
#[class]
pub struct Calls {
    store: CallStore,
}

impl std::fmt::Debug for Calls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `CallStore` owns the SQLite pool; naming the wrapper keeps its Debug
        // independent of database connection state.
        f.debug_struct("Calls").field("store", &self.store).finish()
    }
}

#[class]
impl Calls {
    /// Opens the shared call store used by the local loop.
    pub fn new() -> Self {
        Self::default()
    }

    /// Newest calls, the detailed-mode setting, and storage counts.
    pub async fn snapshot(this: Instance<Self>) -> CallsSnapshot {
        this.with(|calls| calls.store.clone())
            .snapshot(calls::DEFAULT_LIST_LIMIT)
            .await
            .into()
    }

    /// Full call, or `null` after the record was deleted.
    pub async fn detail(
        this: Instance<Self>,
        call_id: String,
    ) -> Result<Option<CallDetail>, Error> {
        let store = this.with(|calls| calls.store.clone());
        let Some(call) = store.llm_call(&call_id).await? else {
            return Ok(None);
        };
        let request = store.llm_call_request(&call_id).await?;
        let chunks = store.llm_call_chunks(&call_id).await?;
        Ok(Some(CallDetail {
            call: call.into(),
            request: request.map(Into::into),
            chunks: chunks.into_iter().map(Into::into).collect(),
        }))
    }

    /// Turns detailed recording on or off for later calls.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the toggle maps 1:1 to a TSX boolean, so the boundary takes the same bool the UI binds to"
    )]
    pub async fn set_detailed(
        this: Instance<Self>,
        detailed: bool,
    ) -> Result<CallsSnapshot, Error> {
        let store = this.with(|calls| calls.store.clone());
        let storage = if detailed {
            PayloadStorage::Detailed
        } else {
            PayloadStorage::Metrics
        };
        store.set_detailed_logging(storage).await?;
        Ok(store.snapshot(calls::DEFAULT_LIST_LIMIT).await.into())
    }

    /// Deletes stored request and response payloads, keeping summaries.
    pub async fn clear_details(this: Instance<Self>) -> Result<CallsSnapshot, Error> {
        this.with(|calls| calls.store.clone())
            .clear_details()
            .await
            .map(Into::into)
    }

    /// Deletes every recorded call.
    pub async fn clear_all(this: Instance<Self>) -> Result<CallsSnapshot, Error> {
        this.with(|calls| calls.store.clone())
            .clear_all()
            .await
            .map(Into::into)
    }
}

impl Default for Calls {
    /// The store is process-wide, so `Default` and `new` are the same operation.
    fn default() -> Self {
        Self {
            store: shared_call_store(),
        }
    }
}

fn shared_plugin_host() -> std::result::Result<PluginHost, plugins::Error> {
    if let Some(host) = PLUGIN_HOST.get() {
        return Ok(host.clone());
    }
    let host = PluginHost::managed()?;
    let installed = PLUGIN_HOST.get_or_init(|| host.clone()).clone();
    Ok(installed)
}

struct BackendWatch {
    sender: watch::Sender<Option<String>>,
    state: Mutex<BackendState>,
    /// Kept alive for as long as the process runs: the backend owns the axum
    /// task Cursor talks to, so dropping it would close the port.
    backend: OnceLock<Backend>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BackendState {
    Idle,
    Starting,
    Running,
}

fn backend_watch() -> &'static Arc<BackendWatch> {
    BACKEND.get_or_init(|| {
        let (sender, _) = watch::channel(None);
        Arc::new(BackendWatch {
            sender,
            state: Mutex::new(BackendState::Idle),
            backend: OnceLock::new(),
        })
    })
}

fn backend_state(watch: &BackendWatch) -> parking_lot::MutexGuard<'_, BackendState> {
    watch.state.lock()
}

fn backend_addr() -> watch::Receiver<Option<String>> {
    backend_watch().sender.subscribe()
}

fn start_backend(plugins: PluginHost, providers: providers::ProviderStore) {
    start_backend_on(
        Arc::clone(backend_watch()),
        Backend::start(
            plugins,
            providers,
            shared_call_store(),
            #[cfg(feature = "cursor-capture")]
            Some(shared_exchange_store()),
        ),
    );
}

fn start_backend_on(
    watch: Arc<BackendWatch>,
    start: impl std::future::Future<Output = Result<Backend>> + Send + 'static,
) {
    // Synchronous members run on the engine thread; an async member retries later.
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        tracing::debug!("the local loop backend waits for a runtime");
        return;
    };
    {
        let mut state = backend_state(&watch);
        if *state != BackendState::Idle {
            return;
        }
        *state = BackendState::Starting;
    }
    let starting = runtime.spawn(start);
    runtime.spawn(async move {
        match starting.await {
            Ok(Ok(backend)) => {
                let addr = backend.addr().to_string();
                *backend_state(&watch) = BackendState::Running;
                watch.sender.send_replace(Some(addr));
                if watch.backend.set(backend).is_err() {
                    tracing::error!("the local loop backend started twice");
                }
            }
            Ok(Err(error)) => {
                *backend_state(&watch) = BackendState::Idle;
                watch.sender.send_replace(None);
                tracing::error!(%error, "cannot start the local loop backend");
            }
            Err(error) => {
                *backend_state(&watch) = BackendState::Idle;
                watch.sender.send_replace(None);
                tracing::error!(%error, "local loop backend startup task failed");
            }
        }
    });
}

async fn attach_backend(
    harness: &CursorHarness,
    backend: &mut watch::Receiver<Option<String>>,
) -> std::result::Result<(), HarnessError> {
    if backend.borrow().is_none()
        && let Ok(host) = shared_plugin_host()
        && let Ok(provider_store) = providers::shared_store()
    {
        start_backend(host, provider_store);
    }
    if backend.borrow().is_none() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), backend.changed()).await;
    }
    // Bind the address before the branch so the `watch::Ref` is released here
    // and does not stay borrowed across `set_backend_addr`'s await.
    let addr = backend.borrow().clone();
    if let Some(addr) = addr {
        let addr = addr.parse().map_err(|error| {
            HarnessError::Config(format!("invalid local backend address: {error}"))
        })?;
        harness.set_backend_addr(addr, backend::provides).await?;
    }
    Ok(())
}

static PLUGIN_HOST: OnceLock<PluginHost> = OnceLock::new();
static CALL_STORE: OnceLock<CallStore> = OnceLock::new();
static BACKEND: OnceLock<Arc<BackendWatch>> = OnceLock::new();
#[cfg(feature = "cursor-capture")]
static EXCHANGE_STORE: OnceLock<cursor_capture::ExchangeStore> = OnceLock::new();
#[cfg(feature = "cursor-capture")]
static CAPTURE_ENABLED: OnceLock<Arc<std::sync::atomic::AtomicBool>> = OnceLock::new();

fn shared_call_store() -> CallStore {
    if let Some(store) = CALL_STORE.get() {
        return store.clone();
    }
    let store = CallStore::at(crate::storage::data_dir().map_or_else(
        |error| {
            tracing::error!(%error, "cannot open LLM call records");
            std::env::temp_dir().join("cursor-byok-next-calls.db")
        },
        |dir| dir.join("calls.db"),
    ));
    CALL_STORE.get_or_init(|| store.clone()).clone()
}

/// The process-wide capture store. Production uses the same SQLite file as the
/// standalone `cursor-capture` CLI (`cursor-proxy-debugger.db` under the app
/// data directory), opening it lazily on first capture or debug-UI access so
/// `Harness::new()` and `start_backend()` never block UI startup or tokio
/// worker threads. If opening fails on first use, it degrades to the
/// in-memory window instead of failing startup.
#[cfg(feature = "cursor-capture")]
fn shared_exchange_store() -> cursor_capture::ExchangeStore {
    EXCHANGE_STORE
        .get_or_init(|| {
            let path = crate::storage::data_dir().map_or_else(
                |error| {
                    tracing::error!(%error, "cannot resolve the cursor-capture database path");
                    std::env::temp_dir().join("cursor-proxy-debugger.db")
                },
                |dir| dir.join("cursor-proxy-debugger.db"),
            );
            cursor_capture::ExchangeStore::persistent_lazy(&path, 200)
        })
        .clone()
}

/// The process-wide capture switch, shared with the running MITM proxy.
/// Initialized to `false` until [`Harness::new`] (or [`Harness::set_capture_enabled`])
/// writes the value from `harness.json`.
#[cfg(feature = "cursor-capture")]
fn shared_capture_enabled() -> Arc<std::sync::atomic::AtomicBool> {
    Arc::clone(CAPTURE_ENABLED.get_or_init(|| Arc::new(std::sync::atomic::AtomicBool::new(false))))
}

#[cfg(test)]
mod backend_lifecycle_tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use parking_lot::Mutex;
    use tokio::sync::{Notify, watch};

    use super::{BackendState, backend_state, start_backend_on};
    use crate::{Result, backend::Backend};

    fn isolated_watch() -> Arc<super::BackendWatch> {
        let (sender, _) = watch::channel(None);
        Arc::new(super::BackendWatch {
            sender,
            state: Mutex::new(BackendState::Idle),
            backend: std::sync::OnceLock::new(),
        })
    }

    async fn wait_for_state(watch: &super::BackendWatch, expected: BackendState) {
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                if *backend_state(watch) == expected {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("backend did not reach {expected:?}"));
    }

    async fn wait_for_attempts(attempts: &AtomicUsize) {
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while attempts.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("backend startup future was not polled");
    }

    #[test]
    fn startup_outside_a_runtime_stays_idle() {
        let watch = isolated_watch();
        let started = Arc::new(AtomicUsize::new(0));
        let attempts = Arc::clone(&started);
        start_backend_on(Arc::clone(&watch), async move {
            attempts.fetch_add(1, Ordering::SeqCst);
            std::future::pending::<Result<Backend>>().await
        });
        assert_eq!(started.load(Ordering::SeqCst), 0);
        assert_eq!(*backend_state(&watch), BackendState::Idle);
    }

    #[tokio::test]
    async fn concurrent_calls_start_only_once() {
        let watch = isolated_watch();
        let release = Arc::new(Notify::new());
        let attempts = Arc::new(AtomicUsize::new(0));
        for _ in 0..2 {
            let release = Arc::clone(&release);
            let attempts = Arc::clone(&attempts);
            start_backend_on(Arc::clone(&watch), async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                release.notified().await;
                std::future::pending::<Result<Backend>>().await
            });
        }
        wait_for_state(&watch, BackendState::Starting).await;
        wait_for_attempts(&attempts).await;
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(*watch.sender.borrow(), None);
    }

    #[tokio::test]
    async fn startup_failure_wakes_waiters_and_allows_a_retry() {
        let watch = isolated_watch();
        let mut receiver = watch.sender.subscribe();
        start_backend_on(Arc::clone(&watch), async {
            Err(crate::Error::Protocol("injected startup failure".into()))
        });
        tokio::time::timeout(std::time::Duration::from_secs(1), receiver.changed())
            .await
            .expect("startup failure must wake the status waiter")
            .unwrap();
        assert_eq!(*receiver.borrow(), None);
        assert_eq!(*backend_state(&watch), BackendState::Idle);

        let attempts = Arc::new(AtomicUsize::new(0));
        let retried = Arc::clone(&attempts);
        start_backend_on(Arc::clone(&watch), async move {
            retried.fetch_add(1, Ordering::SeqCst);
            std::future::pending::<Result<Backend>>().await
        });
        wait_for_state(&watch, BackendState::Starting).await;
        wait_for_attempts(&attempts).await;
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn startup_panic_also_allows_a_retry() {
        let watch = isolated_watch();
        start_backend_on(Arc::clone(&watch), async {
            panic!("injected startup panic");
        });
        wait_for_state(&watch, BackendState::Idle).await;
        start_backend_on(
            Arc::clone(&watch),
            std::future::pending::<Result<Backend>>(),
        );
        wait_for_state(&watch, BackendState::Starting).await;
    }
}

#[cfg(test)]
mod harness_bindings_tests {
    use nsh_core::element::{Class, MemberKind};

    use super::Harness;

    const CAPTURE_METHODS: [&str; 4] = [
        "captureEnabled",
        "setCaptureEnabled",
        "debuggerUrl",
        "clearCaptures",
    ];

    #[test]
    fn harness_capture_bindings_match_feature_as_instance_methods() {
        let members = <Harness as Class>::DEF.members;
        for name in CAPTURE_METHODS {
            let found = members.iter().find(|member| member.name == name);
            if cfg!(feature = "cursor-capture") {
                let member = found.unwrap_or_else(|| {
                    panic!("{name} must be generated on Harness when cursor-capture is enabled")
                });
                assert_eq!(
                    member.kind,
                    MemberKind::Method,
                    "{name} must be an instance method on Harness, not {:?}",
                    member.kind
                );
            } else {
                assert!(
                    found.is_none(),
                    "{name} must be absent from Harness when cursor-capture is disabled"
                );
            }
        }
    }
}
