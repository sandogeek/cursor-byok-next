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
}
