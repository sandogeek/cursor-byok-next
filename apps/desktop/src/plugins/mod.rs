//! Owns embedded modules and isolated VMs for trusted built-in plugins.

mod adapters;
mod catalog;
mod descriptor;
mod host;
mod host_calls;
mod invocation;
mod manifest;
mod origin;
mod plugin_fs;
mod state;
pub(crate) mod view_host;
mod vm;
mod wire;
mod worker;

pub use crate::{Error, Result};
pub(crate) use catalog::install::{PackagePreview, RestoreRetained};
pub use descriptor::{
    ADAPTER_ID_PREFIX, ActionNotice, AddMethodDefinition, CommandExecutionResult,
    FormFieldDefinition, ModelId, NoticeLevel, PluginActionDescriptor, PluginBusinessSnapshot,
    PluginDescriptor, PluginModelDescriptor, PluginProviderDescriptor, PluginResourceDescriptor,
    PluginResourceView, PluginViewDescriptor, parse_model_id,
};
pub(crate) use host::UninstallData;
pub use host::{FormSubmitResponse, PluginHost, PluginSnapshot};
pub use manifest::{ActionTarget, PermissionChangeKind, PermissionDiff, PermissionFingerprint};
pub use state::ResourceState;

#[cfg(test)]
pub(crate) fn responses_body_for_test(
    model: &str,
    invocation: &crate::model::ModelInvocation,
) -> Result<serde_json::Value> {
    adapters::responses_body_for_test(model, invocation)
}

/// A user-facing message from the app's `locales/`: the plugin layer's errors
/// are written once, where the app shows them. Returns `key` itself when no
/// engine runs (a crate test), so `t!` never needs a UI to exist.
pub(crate) fn text(key: &str) -> String {
    text_args(key, &[])
}

/// [`text`] with `%{name}` arguments, for a message that names a value the host
/// observed itself (an HTTP status, a count).
pub(crate) fn text_args(key: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    if nsh_core::element::try_global::<nsh_core::i18n::Translations>().is_none() {
        // No engine and no translations: keep the key and the values it would
        // have been given, so a crate test still sees what the host observed.
        let rendered: Vec<String> = args
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        return if rendered.is_empty() {
            key.to_owned()
        } else {
            format!("{key} ({})", rendered.join(", "))
        };
    }
    nsh_core::i18n::translate(key, None, args)
}
