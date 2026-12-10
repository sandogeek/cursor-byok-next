//! Aqua session env so Glass's `grok-agents` inherits the local proxy.
//!
//! Cursor's IDE window reads `settings.json`. The Glass daemon does not: it
//! only honours `HTTPS_PROXY` / `HTTP_PROXY` copied into its launchd job when
//! the process starts. These three variables are the managed signature, written
//! through `launchctl setenv` so a Dock/Spotlight relaunch of Cursor carries
//! them into Molten's engine.

use super::{Error, Result};

const HTTPS_PROXY: &str = "HTTPS_PROXY";
const HTTP_PROXY: &str = "HTTP_PROXY";
const NODE_USE_SYSTEM_CA: &str = "NODE_USE_SYSTEM_CA";
const SYSTEM_CA_ON: &str = "1";

/// Writes the managed session variables when they are unset or already ours.
///
/// A foreign `HTTPS_PROXY` or `HTTP_PROXY` is left alone. Returns whether any
/// variable was written. On platforms without an Aqua session this is a no-op.
pub fn apply_managed_proxy(proxy_url: &str) -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        apply_with(&Launchctl, proxy_url)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = proxy_url;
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
    #[cfg(not(target_os = "macos"))]
    {
        let _ = proxy_url;
        Ok(false)
    }
}

trait SessionVariables {
    fn get(&self, name: &str) -> Result<Option<String>>;
    fn set(&self, name: &str, value: &str) -> Result<()>;
    fn unset(&self, name: &str) -> Result<()>;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    struct MapEnv(RefCell<BTreeMap<String, String>>);

    impl MapEnv {
        fn empty() -> Self {
            Self(RefCell::new(BTreeMap::new()))
        }

        fn with(pairs: &[(&str, &str)]) -> Self {
            Self(RefCell::new(
                pairs
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                    .collect(),
            ))
        }
    }

    impl SessionVariables for MapEnv {
        fn get(&self, name: &str) -> Result<Option<String>> {
            Ok(self.0.borrow().get(name).cloned())
        }

        fn set(&self, name: &str, value: &str) -> Result<()> {
            self.0
                .borrow_mut()
                .insert(name.to_owned(), value.to_owned());
            Ok(())
        }

        fn unset(&self, name: &str) -> Result<()> {
            self.0.borrow_mut().remove(name);
            Ok(())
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
        assert!(env.0.borrow().is_empty());
        assert!(!clear_with(&env, URL).unwrap());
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
        assert!(env.0.borrow().is_empty());
    }
}
