//! Session environment variables so Glass's `grok-agents` inherits the local proxy.
//!
//! Cursor's IDE window reads `settings.json`. The Glass daemon does not: it
//! only honours `HTTPS_PROXY` / `HTTP_PROXY` inherited when the daemon starts.
//! These three variables are the managed signature:
//! - macOS: written through `launchctl setenv` so Dock/Spotlight launches carry
//!   them into Molten's engine and launchd `EnvironmentVariables`.
//! - Windows: written to `HKCU\Environment` with a `WM_SETTINGCHANGE`
//!   broadcast so Explorer/Start Menu launches carry them into `Cursor.exe` and
//!   `helpers\node.exe`.

use super::{Error, Result};

const HTTPS_PROXY: &str = "HTTPS_PROXY";
const HTTP_PROXY: &str = "HTTP_PROXY";
const NODE_USE_SYSTEM_CA: &str = "NODE_USE_SYSTEM_CA";
const SYSTEM_CA_ON: &str = "1";

/// Writes the managed session variables when they are unset or already ours.
///
/// A foreign `HTTPS_PROXY` or `HTTP_PROXY` is left alone. Returns whether any
/// variable was written. On platforms without a managed GUI session this is a no-op.
pub fn apply_managed_proxy(proxy_url: &str) -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        apply_with(&Launchctl, proxy_url)
    }
    #[cfg(target_os = "windows")]
    {
        apply_with(&WindowsUserEnv, proxy_url)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = proxy_url;
        Ok(false)
    }
}

/// Whether the Windows user `Path` in `HKCU\Environment` already contains `entry`.
#[cfg(target_os = "windows")]
pub(super) fn user_path_contains(entry: &str) -> bool {
    let Ok(Some(key)) = RegKey::open_read() else {
        return false;
    };
    let Ok(Some(current)) = key.get_string("Path") else {
        return false;
    };
    windows_path_contains(&current, entry)
}

/// Adds `entry` to `HKCU\Environment\Path` (as `REG_EXPAND_SZ`) if absent, and
/// broadcasts `WM_SETTINGCHANGE`.
#[cfg(target_os = "windows")]
pub(super) fn ensure_user_path_entry(entry: &str) -> Result<()> {
    let current = match RegKey::open_read()? {
        Some(key) => key.get_string("Path")?.unwrap_or_default(),
        None => String::new(),
    };
    if windows_path_contains(&current, entry) {
        return Ok(());
    }
    let updated = add_windows_path_entry(&current, entry);
    let key = RegKey::open_write()?;
    key.set_expand_string("Path", &updated)?;
    WindowsUserEnv.notify_changed();
    Ok(())
}

/// Removes `entry` from `HKCU\Environment\Path` if present, and broadcasts
/// `WM_SETTINGCHANGE`.
#[cfg(target_os = "windows")]
pub(super) fn remove_user_path_entry(entry: &str) -> Result<()> {
    let current = match RegKey::open_read()? {
        Some(key) => key.get_string("Path")?.unwrap_or_default(),
        None => return Ok(()),
    };
    let Some(updated) = remove_windows_path_entry(&current, entry) else {
        return Ok(());
    };
    let key = RegKey::open_write()?;
    key.set_expand_string("Path", &updated)?;
    WindowsUserEnv.notify_changed();
    Ok(())
}

#[cfg(any(test, target_os = "windows"))]
fn normalize_windows_path_entry(entry: &str) -> String {
    entry.trim().trim_end_matches(['\\', '/']).to_lowercase()
}

#[cfg(any(test, target_os = "windows"))]
fn windows_path_contains(path_value: &str, entry: &str) -> bool {
    let want = normalize_windows_path_entry(entry);
    !want.is_empty()
        && path_value
            .split(';')
            .any(|part| normalize_windows_path_entry(part) == want)
}

#[cfg(any(test, target_os = "windows"))]
fn add_windows_path_entry(path_value: &str, entry: &str) -> String {
    if windows_path_contains(path_value, entry) {
        return path_value.to_owned();
    }
    let trimmed = path_value.trim_end_matches(';');
    if trimmed.is_empty() {
        entry.to_owned()
    } else {
        format!("{trimmed};{entry}")
    }
}

#[cfg(any(test, target_os = "windows"))]
fn remove_windows_path_entry(path_value: &str, entry: &str) -> Option<String> {
    if !windows_path_contains(path_value, entry) {
        return None;
    }
    let want = normalize_windows_path_entry(entry);
    let kept: Vec<&str> = path_value
        .split(';')
        .filter(|part| !part.trim().is_empty() && normalize_windows_path_entry(part) != want)
        .collect();
    Some(kept.join(";"))
}

/// Configures `builder` so outbound requests never route through the managed
/// `HTTPS_PROXY` / `HTTP_PROXY` that this app itself wrote to the GUI session
/// environment (`launchctl setenv` / `HKCU\Environment`) for Cursor Glass.
///
/// When this app restarts from Dock/Spotlight/Explorer, it inherits the
/// previous run's managed loopback proxy (now closed -> `Connection refused`)
/// or its own fixed port (proxy loop). Dropping env proxies and re-attaching
/// only the real OS system proxy (when configured) avoids both failure modes
/// without mutating process-wide environment variables.
pub fn configure_outbound_proxy(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    let tls_proxy = env_var_either(HTTPS_PROXY, "https_proxy");
    let plain_proxy = env_var_either(HTTP_PROXY, "http_proxy");
    let system_ca = std::env::var(NODE_USE_SYSTEM_CA).ok();
    if !inherited_managed_proxy_env(
        tls_proxy.as_deref(),
        plain_proxy.as_deref(),
        system_ca.as_deref(),
    ) {
        return builder;
    }
    tracing::info!(
        https_proxy = tls_proxy.as_deref().unwrap_or(""),
        http_proxy = plain_proxy.as_deref().unwrap_or(""),
        "ignoring inherited managed session proxy on outbound HTTP client"
    );
    let builder = builder.no_proxy();
    #[cfg(target_os = "macos")]
    let builder = match read_macos_system_proxy() {
        Some(system_proxy) => apply_system_proxy(builder, &system_proxy),
        None => builder,
    };
    builder
}

fn env_var_either(upper: &str, lower: &str) -> Option<String> {
    std::env::var(upper)
        .or_else(|_| std::env::var(lower))
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn inherited_managed_proxy_env(
    tls_proxy: Option<&str>,
    plain_proxy: Option<&str>,
    node_use_system_ca: Option<&str>,
) -> bool {
    node_use_system_ca == Some(SYSTEM_CA_ON)
        && [tls_proxy, plain_proxy]
            .into_iter()
            .flatten()
            .any(is_loopback_http_proxy)
}

#[cfg(any(test, target_os = "macos"))]
#[derive(Debug, Default, PartialEq, Eq)]
struct MacosSystemProxy {
    http: Option<String>,
    https: Option<String>,
    no_proxy: Option<String>,
}

#[cfg(target_os = "macos")]
fn read_macos_system_proxy() -> Option<MacosSystemProxy> {
    let output = std::process::Command::new("scutil")
        .arg("--proxy")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    Some(parse_macos_scutil_proxy(&stdout))
}

#[cfg(target_os = "macos")]
fn apply_system_proxy(
    mut builder: reqwest::ClientBuilder,
    system: &MacosSystemProxy,
) -> reqwest::ClientBuilder {
    let no_proxy = system
        .no_proxy
        .as_deref()
        .and_then(reqwest::NoProxy::from_string);
    if let Some(url) = &system.https {
        match reqwest::Proxy::https(url) {
            Ok(proxy) => builder = builder.proxy(proxy.no_proxy(no_proxy.clone())),
            Err(error) => tracing::warn!(%error, url, "ignoring invalid macOS HTTPS system proxy"),
        }
    }
    if let Some(url) = &system.http {
        match reqwest::Proxy::http(url) {
            Ok(proxy) => builder = builder.proxy(proxy.no_proxy(no_proxy)),
            Err(error) => tracing::warn!(%error, url, "ignoring invalid macOS HTTP system proxy"),
        }
    }
    builder
}

#[cfg(any(test, target_os = "macos"))]
#[derive(Default)]
struct ScutilEndpoint<'a> {
    enabled: bool,
    host: Option<&'a str>,
    port: Option<&'a str>,
}

#[cfg(any(test, target_os = "macos"))]
impl ScutilEndpoint<'_> {
    fn into_url(self) -> Option<String> {
        if !self.enabled {
            return None;
        }
        Some(format!("http://{}:{}", self.host?, self.port?))
    }
}

#[cfg(any(test, target_os = "macos"))]
fn parse_macos_scutil_proxy(output: &str) -> MacosSystemProxy {
    let mut plain = ScutilEndpoint::default();
    let mut tls = ScutilEndpoint::default();
    let mut in_exceptions = false;
    let mut exceptions = Vec::new();

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if in_exceptions {
            if line == "}" {
                in_exceptions = false;
                continue;
            }
            if let Some((_, value)) = line.split_once(':')
                && let Some(entry) = normalize_macos_no_proxy_entry(value.trim())
            {
                exceptions.push(entry);
            }
            continue;
        }
        if line.starts_with("ExceptionsList") && line.contains('{') {
            in_exceptions = true;
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "HTTPEnable" => plain.enabled = value == "1",
            "HTTPProxy" if !value.is_empty() => plain.host = Some(value),
            "HTTPPort" if !value.is_empty() => plain.port = Some(value),
            "HTTPSEnable" => tls.enabled = value == "1",
            "HTTPSProxy" if !value.is_empty() => tls.host = Some(value),
            "HTTPSPort" if !value.is_empty() => tls.port = Some(value),
            _ => {}
        }
    }

    MacosSystemProxy {
        http: plain.into_url(),
        https: tls.into_url(),
        no_proxy: (!exceptions.is_empty()).then(|| exceptions.join(",")),
    }
}

#[cfg(any(test, target_os = "macos"))]
fn normalize_macos_no_proxy_entry(entry: &str) -> Option<String> {
    let trimmed = entry.trim();
    if trimmed.is_empty() || trimmed == "*" {
        return None;
    }
    if trimmed == "127.*" {
        return Some("127.0.0.0/8".into());
    }
    if trimmed == "10.*" {
        return Some("10.0.0.0/8".into());
    }
    if trimmed == "192.168.*" {
        return Some("192.168.0.0/16".into());
    }
    if let Some(rest) = trimmed.strip_prefix("*.") {
        return (!rest.is_empty() && !rest.contains('*')).then(|| format!(".{rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix('*') {
        return (!rest.is_empty() && !rest.contains('*')).then(|| format!(".{rest}"));
    }
    (!trimmed.contains('*')).then(|| trimmed.to_owned())
}

/// Removes any managed session proxy signature (`HTTPS_PROXY` / `HTTP_PROXY`
/// pointing at loopback HTTP together with `NODE_USE_SYSTEM_CA=1`), regardless
/// of which local port wrote it. A foreign proxy is never touched.
pub fn clear_any_managed_proxy() -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        clear_any_with(&Launchctl)
    }
    #[cfg(target_os = "windows")]
    {
        clear_any_with(&WindowsUserEnv)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Ok(false)
    }
}

/// Removes the managed session variables when they still name `proxy_url`.
///
/// Returns whether anything was removed. A foreign proxy is not touched.
pub fn clear_managed_proxy(proxy_url: &str) -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        clear_with(&Launchctl, proxy_url)
    }
    #[cfg(target_os = "windows")]
    {
        clear_with(&WindowsUserEnv, proxy_url)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = proxy_url;
        Ok(false)
    }
}

trait SessionVariables {
    fn get(&self, name: &str) -> Result<Option<String>>;
    fn set(&self, name: &str, value: &str) -> Result<()>;
    fn unset(&self, name: &str) -> Result<()>;
    fn notify_changed(&self) {}
}

fn desired(proxy_url: &str) -> [(&'static str, &str); 3] {
    [
        (HTTPS_PROXY, proxy_url),
        (HTTP_PROXY, proxy_url),
        (NODE_USE_SYSTEM_CA, SYSTEM_CA_ON),
    ]
}

fn apply_with(env: &impl SessionVariables, proxy_url: &str) -> Result<bool> {
    if !is_loopback_http_proxy(proxy_url) {
        return Err(Error::Config(
            "the Glass session proxy must be a loopback http URL".into(),
        ));
    }
    if !proxy_is_replaceable(env.get(HTTPS_PROXY)?.as_deref(), proxy_url)
        || !proxy_is_replaceable(env.get(HTTP_PROXY)?.as_deref(), proxy_url)
        || !system_ca_is_replaceable(env.get(NODE_USE_SYSTEM_CA)?.as_deref())
    {
        return Ok(false);
    }
    let mut changed = false;
    for (name, want) in desired(proxy_url) {
        if env.get(name)? != Some(want.to_owned()) {
            env.set(name, want)?;
            changed = true;
        }
    }
    if changed {
        env.notify_changed();
    }
    Ok(changed)
}

fn proxy_is_replaceable(have: Option<&str>, want: &str) -> bool {
    match have {
        None => true,
        Some(have) => have == want || is_loopback_http_proxy(have),
    }
}

fn system_ca_is_replaceable(have: Option<&str>) -> bool {
    matches!(have, None | Some(SYSTEM_CA_ON))
}

fn clear_with(env: &impl SessionVariables, proxy_url: &str) -> Result<bool> {
    let mut cleared_proxy = false;
    for name in [HTTPS_PROXY, HTTP_PROXY] {
        if env.get(name)?.as_deref() == Some(proxy_url) {
            env.unset(name)?;
            cleared_proxy = true;
        }
    }
    if cleared_proxy && env.get(NODE_USE_SYSTEM_CA)?.as_deref() == Some(SYSTEM_CA_ON) {
        env.unset(NODE_USE_SYSTEM_CA)?;
    }
    if cleared_proxy {
        env.notify_changed();
    }
    Ok(cleared_proxy)
}

fn clear_any_with(env: &impl SessionVariables) -> Result<bool> {
    if env.get(NODE_USE_SYSTEM_CA)?.as_deref() != Some(SYSTEM_CA_ON) {
        return Ok(false);
    }
    let tls_val = env.get(HTTPS_PROXY)?;
    let plain_val = env.get(HTTP_PROXY)?;
    if !tls_val.as_deref().is_some_and(is_loopback_http_proxy)
        && !plain_val.as_deref().is_some_and(is_loopback_http_proxy)
    {
        return Ok(false);
    }
    let mut cleared = false;
    if tls_val.as_deref().is_some_and(is_loopback_http_proxy) {
        env.unset(HTTPS_PROXY)?;
        cleared = true;
    }
    if plain_val.as_deref().is_some_and(is_loopback_http_proxy) {
        env.unset(HTTP_PROXY)?;
        cleared = true;
    }
    if cleared {
        env.unset(NODE_USE_SYSTEM_CA)?;
        env.notify_changed();
    }
    Ok(cleared)
}

fn is_loopback_http_proxy(proxy_url: &str) -> bool {
    let Ok(url) = url::Url::parse(proxy_url) else {
        return false;
    };
    url.scheme() == "http"
        && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "::1"))
        && url.port().is_some()
}

#[cfg(target_os = "macos")]
struct Launchctl;

#[cfg(target_os = "macos")]
impl SessionVariables for Launchctl {
    fn get(&self, name: &str) -> Result<Option<String>> {
        let output = launchctl(&["getenv", name])?;
        if !output.status.success() {
            return Ok(None);
        }
        let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok((!value.is_empty()).then_some(value))
    }

    fn set(&self, name: &str, value: &str) -> Result<()> {
        launchctl_ok(&["setenv", name, value])
    }

    fn unset(&self, name: &str) -> Result<()> {
        launchctl_ok(&["unsetenv", name])
    }
}

#[cfg(target_os = "macos")]
fn launchctl(args: &[&str]) -> Result<std::process::Output> {
    std::process::Command::new("launchctl")
        .args(args)
        .output()
        .map_err(|error| Error::Process(format!("launchctl {}: {error}", args.join(" "))))
}

#[cfg(target_os = "macos")]
fn launchctl_ok(args: &[&str]) -> Result<()> {
    let output = launchctl(args)?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(Error::Process(if stderr.is_empty() {
        format!("launchctl {} failed", args.join(" "))
    } else {
        format!("launchctl {}: {stderr}", args.join(" "))
    }))
}

#[cfg(target_os = "windows")]
const ENVIRONMENT_SUBKEY: *const u16 = windows_sys::w!("Environment");
#[cfg(target_os = "windows")]
const ENVIRONMENT_PARAM: *const u16 = windows_sys::w!("Environment");
#[cfg(target_os = "windows")]
const WM_SETTINGCHANGE_TIMEOUT_MS: u32 = 5_000;

#[cfg(target_os = "windows")]
struct WindowsUserEnv;

#[cfg(target_os = "windows")]
impl SessionVariables for WindowsUserEnv {
    fn get(&self, name: &str) -> Result<Option<String>> {
        let Some(key) = RegKey::open_read()? else {
            return Ok(None);
        };
        key.get_string(name)
    }

    fn set(&self, name: &str, value: &str) -> Result<()> {
        let key = RegKey::open_write()?;
        key.set_string(name, value)
    }

    fn unset(&self, name: &str) -> Result<()> {
        let Some(key) = RegKey::open_delete()? else {
            return Ok(());
        };
        key.delete_value(name)
    }

    fn notify_changed(&self) {
        use std::ptr;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
        };

        // SAFETY: `HWND_BROADCAST`, `WM_SETTINGCHANGE`, and `ENVIRONMENT_PARAM`
        // notify Explorer and top-level windows that `HKCU\Environment`
        // changed; `SMTO_ABORTIFHUNG` prevents hung windows from stalling takeover.
        let sent = unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                ENVIRONMENT_PARAM.addr().cast_signed(),
                SMTO_ABORTIFHUNG,
                WM_SETTINGCHANGE_TIMEOUT_MS,
                ptr::null_mut(),
            )
        };
        if sent == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "WM_SETTINGCHANGE broadcast for Cursor Glass proxy env did not finish cleanly"
            );
        }
    }
}

#[cfg(target_os = "windows")]
struct RegKey(windows_sys::Win32::System::Registry::HKEY);

#[cfg(target_os = "windows")]
impl RegKey {
    fn open_read() -> Result<Option<Self>> {
        use std::ptr;
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, KEY_READ, RegOpenKeyExW};

        let mut handle = ptr::null_mut();
        // SAFETY: `HKEY_CURRENT_USER` and `ENVIRONMENT_SUBKEY` are valid static
        // inputs and `handle` receives the opened `HKCU\Environment` key.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                ENVIRONMENT_SUBKEY,
                0,
                KEY_READ,
                &raw mut handle,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            return Err(win32_reg_error("open", "HKCU\\Environment", status));
        }
        Ok(Some(Self(handle)))
    }

    fn open_write() -> Result<Self> {
        use std::ptr;
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, RegCreateKeyExW,
        };

        let mut handle = ptr::null_mut();
        // SAFETY: `HKEY_CURRENT_USER` and `ENVIRONMENT_SUBKEY` are valid static
        // inputs and `handle` receives the opened or created `HKCU\Environment` key.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                ENVIRONMENT_SUBKEY,
                0,
                ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                ptr::null(),
                &raw mut handle,
                ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(win32_reg_error("create", "HKCU\\Environment", status));
        }
        Ok(Self(handle))
    }

    fn open_delete() -> Result<Option<Self>> {
        use std::ptr;
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, KEY_SET_VALUE, RegOpenKeyExW,
        };

        let mut handle = ptr::null_mut();
        // SAFETY: `HKEY_CURRENT_USER` and `ENVIRONMENT_SUBKEY` are valid static
        // inputs and `handle` receives the opened `HKCU\Environment` key.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                ENVIRONMENT_SUBKEY,
                0,
                KEY_SET_VALUE,
                &raw mut handle,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            return Err(win32_reg_error("open", "HKCU\\Environment", status));
        }
        Ok(Some(Self(handle)))
    }

    fn get_string(&self, name: &str) -> Result<Option<String>> {
        use std::ptr;
        use windows_sys::Win32::Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, ERROR_UNSUPPORTED_TYPE,
        };
        use windows_sys::Win32::System::Registry::{
            RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
        };

        let wide_name = encode_wide(name);
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
        for _ in 0..4 {
            let mut byte_len: u32 = 0;
            // SAFETY: `self.0` is an open registry key and `wide_name` is
            // null-terminated UTF-16; passing null `pvData` queries the size.
            let status = unsafe {
                RegGetValueW(
                    self.0,
                    ptr::null(),
                    wide_name.as_ptr(),
                    flags,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &raw mut byte_len,
                )
            };
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if status == ERROR_UNSUPPORTED_TYPE {
                // Leave non-string entries untouched as foreign configuration.
                return Ok(Some("<non-string>".to_owned()));
            }
            if status != ERROR_SUCCESS && status != ERROR_MORE_DATA {
                return Err(win32_reg_error("read", name, status));
            }
            if byte_len == 0 {
                return Ok(None);
            }
            let word_len = usize::try_from(byte_len)
                .map_err(|_| Error::Config(format!("registry value {name} length overflow")))?
                .div_ceil(2);
            let mut words = vec![0u16; word_len];
            let mut actual_bytes = u32::try_from(std::mem::size_of_val(words.as_slice()))
                .map_err(|_| Error::Config(format!("registry value {name} is too large")))?;
            // SAFETY: `words` is a writable buffer of `actual_bytes` bytes for `RegGetValueW`.
            let read_status = unsafe {
                RegGetValueW(
                    self.0,
                    ptr::null(),
                    wide_name.as_ptr(),
                    flags,
                    ptr::null_mut(),
                    words.as_mut_ptr().cast(),
                    &raw mut actual_bytes,
                )
            };
            match read_status {
                ERROR_SUCCESS => {
                    let read_words = usize::try_from(actual_bytes)
                        .map_or(words.len(), |bytes| bytes.div_ceil(2).min(words.len()));
                    return Ok(decode_reg_sz(&words[..read_words]));
                }
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_MORE_DATA => continue,
                ERROR_UNSUPPORTED_TYPE => return Ok(Some("<non-string>".to_owned())),
                other => return Err(win32_reg_error("read", name, other)),
            }
        }
        Err(Error::Process(format!(
            "HKCU\\Environment {name} kept changing while reading"
        )))
    }

    fn set_string(&self, name: &str, value: &str) -> Result<()> {
        use windows_sys::Win32::System::Registry::REG_SZ;
        self.set_typed_string(name, value, REG_SZ)
    }

    fn set_expand_string(&self, name: &str, value: &str) -> Result<()> {
        use windows_sys::Win32::System::Registry::REG_EXPAND_SZ;
        self.set_typed_string(name, value, REG_EXPAND_SZ)
    }

    fn set_typed_string(&self, name: &str, value: &str, value_type: u32) -> Result<()> {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::RegSetValueExW;

        let wide_name = encode_wide(name);
        let wide_value = encode_wide(value);
        let byte_len = u32::try_from(std::mem::size_of_val(wide_value.as_slice()))
            .map_err(|_| Error::Config(format!("registry value {name} is too large")))?;
        // SAFETY: `self.0` is open with `KEY_SET_VALUE`, `wide_name` is
        // null-terminated UTF-16, and `wide_value` spans `byte_len` bytes.
        let status = unsafe {
            RegSetValueExW(
                self.0,
                wide_name.as_ptr(),
                0,
                value_type,
                wide_value.as_ptr().cast(),
                byte_len,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(win32_reg_error("write", name, status))
        }
    }

    fn delete_value(&self, name: &str) -> Result<()> {
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows_sys::Win32::System::Registry::RegDeleteValueW;

        let wide_name = encode_wide(name);
        // SAFETY: `self.0` is open with `KEY_SET_VALUE` and `wide_name` is null-terminated UTF-16.
        let status = unsafe { RegDeleteValueW(self.0, wide_name.as_ptr()) };
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(win32_reg_error("delete", name, status))
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for RegKey {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` came from `RegOpenKeyExW` or `RegCreateKeyExW` and is closed once.
            unsafe { windows_sys::Win32::System::Registry::RegCloseKey(self.0) };
        }
    }
}

#[cfg(target_os = "windows")]
fn win32_reg_error(action: &str, name: &str, status: u32) -> Error {
    let raw = i32::try_from(status).map_or_else(
        |_| format!("code {status}"),
        |code| std::io::Error::from_raw_os_error(code).to_string(),
    );
    Error::Process(format!("cannot {action} HKCU\\Environment {name}: {raw}"))
}

#[cfg(target_os = "windows")]
fn encode_wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(any(test, target_os = "windows"))]
fn decode_reg_sz(words: &[u16]) -> Option<String> {
    let end = words
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(words.len());
    let decoded = String::from_utf16_lossy(&words[..end]);
    let trimmed = decoded.trim();
    (!trimmed.is_empty()).then_some(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    struct MapEnv {
        vars: RefCell<BTreeMap<String, String>>,
        notified: Cell<usize>,
    }

    impl MapEnv {
        fn empty() -> Self {
            Self {
                vars: RefCell::new(BTreeMap::new()),
                notified: Cell::new(0),
            }
        }

        fn with(pairs: &[(&str, &str)]) -> Self {
            Self {
                vars: RefCell::new(
                    pairs
                        .iter()
                        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                        .collect(),
                ),
                notified: Cell::new(0),
            }
        }
    }

    impl SessionVariables for MapEnv {
        fn get(&self, name: &str) -> Result<Option<String>> {
            Ok(self.vars.borrow().get(name).cloned())
        }

        fn set(&self, name: &str, value: &str) -> Result<()> {
            self.vars
                .borrow_mut()
                .insert(name.to_owned(), value.to_owned());
            Ok(())
        }

        fn unset(&self, name: &str) -> Result<()> {
            self.vars.borrow_mut().remove(name);
            Ok(())
        }

        fn notify_changed(&self) {
            self.notified.set(self.notified.get() + 1);
        }
    }

    const URL: &str = "http://127.0.0.1:57332";

    #[test]
    fn writes_the_managed_signature_when_unset() {
        let env = MapEnv::empty();
        assert!(apply_with(&env, URL).unwrap());
        assert_eq!(env.get(HTTPS_PROXY).unwrap().as_deref(), Some(URL));
        assert_eq!(env.get(HTTP_PROXY).unwrap().as_deref(), Some(URL));
        assert_eq!(
            env.get(NODE_USE_SYSTEM_CA).unwrap().as_deref(),
            Some(SYSTEM_CA_ON)
        );
        assert!(!apply_with(&env, URL).unwrap());
        assert_eq!(env.notified.get(), 1);
    }

    #[test]
    fn does_not_overwrite_a_foreign_https_proxy() {
        let env = MapEnv::with(&[(HTTPS_PROXY, "http://corp-proxy.example:3128")]);
        assert!(!apply_with(&env, URL).unwrap());
        assert_eq!(env.get(HTTP_PROXY).unwrap(), None);
        assert_eq!(env.get(NODE_USE_SYSTEM_CA).unwrap(), None);
        assert!(!clear_with(&env, URL).unwrap());
        assert_eq!(
            env.get(HTTPS_PROXY).unwrap().as_deref(),
            Some("http://corp-proxy.example:3128")
        );
    }

    #[test]
    fn clearing_removes_only_our_proxy_url() {
        let env = MapEnv::empty();
        apply_with(&env, URL).unwrap();
        assert!(clear_with(&env, URL).unwrap());
        assert!(env.vars.borrow().is_empty());
        assert_eq!(env.notified.get(), 2);
        assert!(!clear_with(&env, URL).unwrap());
        assert_eq!(env.notified.get(), 2);
    }

    #[test]
    fn clearing_a_different_port_leaves_the_current_signature() {
        let env = MapEnv::empty();
        apply_with(&env, URL).unwrap();
        assert!(!clear_with(&env, "http://127.0.0.1:41000").unwrap());
        assert_eq!(env.get(HTTPS_PROXY).unwrap().as_deref(), Some(URL));
    }

    #[test]
    fn a_port_change_rewrites_the_proxy_variables() {
        let env = MapEnv::empty();
        apply_with(&env, URL).unwrap();
        let next = "http://127.0.0.1:41000";
        assert!(apply_with(&env, next).unwrap());
        assert_eq!(env.get(HTTPS_PROXY).unwrap().as_deref(), Some(next));
        assert_eq!(env.get(HTTP_PROXY).unwrap().as_deref(), Some(next));
        assert_eq!(
            env.get(NODE_USE_SYSTEM_CA).unwrap().as_deref(),
            Some(SYSTEM_CA_ON)
        );
    }

    #[test]
    fn does_not_overwrite_a_disabled_system_ca_flag() {
        let env = MapEnv::with(&[(NODE_USE_SYSTEM_CA, "0")]);
        assert!(!apply_with(&env, URL).unwrap());
        assert_eq!(env.get(HTTPS_PROXY).unwrap(), None);
        assert_eq!(env.get(NODE_USE_SYSTEM_CA).unwrap().as_deref(), Some("0"));
    }

    #[test]
    fn rejects_a_non_loopback_proxy_url() {
        let env = MapEnv::empty();
        assert!(apply_with(&env, "http://example.com:8080").is_err());
        assert!(env.vars.borrow().is_empty());
        assert_eq!(env.notified.get(), 0);
    }

    #[test]
    fn decodes_windows_registry_utf16_strings() {
        let mut units: Vec<u16> = " http://127.0.0.1:39831 \0ignored".encode_utf16().collect();
        assert_eq!(
            decode_reg_sz(&units).as_deref(),
            Some("http://127.0.0.1:39831")
        );
        units = "   \0".encode_utf16().collect();
        assert_eq!(decode_reg_sz(&units), None);
        assert_eq!(decode_reg_sz(&[]), None);
    }

    #[test]
    fn adds_and_removes_windows_path_entries_case_insensitively() {
        let entry = r"C:\Users\demo\.cursor-byok-next\cli\bin";
        let base = r"%USERPROFILE%\bin;C:\Tools";
        assert!(!windows_path_contains(base, entry));

        let added = add_windows_path_entry(base, entry);
        assert!(windows_path_contains(&added, entry));
        assert!(windows_path_contains(
            &added,
            r"c:\users\demo\.cursor-byok-next\cli\bin\"
        ));
        assert_eq!(add_windows_path_entry(&added, entry), added);

        let removed = remove_windows_path_entry(&added, entry).unwrap();
        assert_eq!(removed, base);
        assert_eq!(remove_windows_path_entry(&removed, entry), None);
    }

    #[test]
    fn detects_only_inherited_managed_proxy_signature() {
        assert!(inherited_managed_proxy_env(
            Some("http://127.0.0.1:50229"),
            Some("http://127.0.0.1:50229"),
            Some("1"),
        ));
        // Foreign proxy with NODE_USE_SYSTEM_CA=1 is not ours.
        assert!(!inherited_managed_proxy_env(
            Some("http://corp-proxy.example:3128"),
            Some("http://corp-proxy.example:3128"),
            Some("1"),
        ));
        // User's own local proxy without NODE_USE_SYSTEM_CA=1 is not ours.
        assert!(!inherited_managed_proxy_env(
            Some("http://127.0.0.1:7890"),
            Some("http://127.0.0.1:7890"),
            None,
        ));
    }

    #[test]
    fn parses_macos_scutil_proxy_and_normalizes_exceptions() {
        let sample = "\
<dictionary> {
  ExceptionsList : <array> {
    0 : *zhihu.com
    1 : *.local
    2 : localhost
    3 : 127.*
    4 : 172.2*
    5 : 192.168.*
  }
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7890
  HTTPSProxy : 127.0.0.1
}";
        assert_eq!(
            parse_macos_scutil_proxy(sample),
            MacosSystemProxy {
                http: Some("http://127.0.0.1:7890".into()),
                https: Some("http://127.0.0.1:7890".into()),
                no_proxy: Some(".zhihu.com,.local,localhost,127.0.0.0/8,192.168.0.0/16".into()),
            }
        );

        let disabled = "\
<dictionary> {
  HTTPEnable : 0
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 0
  HTTPSPort : 7890
  HTTPSProxy : 127.0.0.1
}";
        assert_eq!(
            parse_macos_scutil_proxy(disabled),
            MacosSystemProxy::default()
        );
    }

    #[test]
    fn clear_any_removes_only_managed_loopback_signature() {
        let managed = MapEnv::with(&[
            (HTTPS_PROXY, "http://127.0.0.1:50229"),
            (HTTP_PROXY, "http://127.0.0.1:50229"),
            (NODE_USE_SYSTEM_CA, SYSTEM_CA_ON),
        ]);
        assert!(clear_any_with(&managed).unwrap());
        assert_eq!(managed.get(HTTPS_PROXY).unwrap(), None);
        assert_eq!(managed.get(HTTP_PROXY).unwrap(), None);
        assert_eq!(managed.get(NODE_USE_SYSTEM_CA).unwrap(), None);
        assert_eq!(managed.notified.get(), 1);

        let foreign = MapEnv::with(&[
            (HTTPS_PROXY, "http://corp-proxy.example:3128"),
            (HTTP_PROXY, "http://corp-proxy.example:3128"),
            (NODE_USE_SYSTEM_CA, SYSTEM_CA_ON),
        ]);
        assert!(!clear_any_with(&foreign).unwrap());
        assert_eq!(
            foreign.get(HTTPS_PROXY).unwrap().as_deref(),
            Some("http://corp-proxy.example:3128")
        );

        let user_clash = MapEnv::with(&[
            (HTTPS_PROXY, "http://127.0.0.1:7890"),
            (HTTP_PROXY, "http://127.0.0.1:7890"),
        ]);
        assert!(!clear_any_with(&user_clash).unwrap());
        assert_eq!(
            user_clash.get(HTTPS_PROXY).unwrap().as_deref(),
            Some("http://127.0.0.1:7890")
        );
    }
}
