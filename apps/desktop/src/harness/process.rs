//! Quits Cursor and Glass's agent-host daemon so a fresh proxy env applies.
//!
//! This is an accelerator, never a requirement: a failed probe or kill is
//! reported as `false` and takeover continues, because Cursor reads the
//! setting again the next time it starts. On macOS, Molten's `grok-agents`
//! daemon is launchd-managed and must be booted out after Cursor (and its
//! engine) are gone, or the engine would kickstart it with the old environment.

#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::Output;
#[cfg(target_os = "macos")]
use std::time::Duration;

use super::Result;
use tokio::process::Command;

/// `CREATE_NO_WINDOW`, so a probed process does not flash a console window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
fn hide_console(command: &mut Command) {
    command.creation_flags(CREATE_NO_WINDOW);
}

/// Molten's engine names launchd jobs `{bundleId}.agent-host.{12-hex}.{suffix}`.
#[cfg(any(test, target_os = "macos"))]
const AGENT_HOST_LABEL: &str = ".agent-host.";
#[cfg(target_os = "macos")]
const GROK_AGENTS: &str = "grok-agents";
#[cfg(target_os = "macos")]
const LAUNCHCTL_TIMEOUT: Duration = Duration::from_secs(5);

/// Ends a running Cursor. `Ok(false)` means there was none to end.
pub async fn terminate_cursor() -> Result<bool> {
    terminate_platform_cursor().await
}

#[cfg(target_os = "macos")]
async fn terminate_platform_cursor() -> Result<bool> {
    // Cursor's engine utilityProcess must die before bootout, or it will
    // kickstart grok-agents again with the environment it already has.
    let cursor = terminate_unix_process("Cursor").await;
    if let Err(error) = bootout_agent_host_jobs().await {
        tracing::warn!(%error, "could not boot out Cursor Glass agent-host jobs");
    }
    match terminate_unix_process(GROK_AGENTS).await {
        Ok(true) => tracing::info!("quit grok-agents so the proxy env applies"),
        Ok(false) => {}
        Err(error) => tracing::warn!(%error, "could not quit grok-agents"),
    }
    cursor
}

#[cfg(target_os = "linux")]
async fn terminate_platform_cursor() -> Result<bool> {
    terminate_unix_process("cursor").await?;
    terminate_unix_process("Cursor").await
}

/// `pgrep`/`pkill` exit code for "no process matched".
#[cfg(any(target_os = "macos", target_os = "linux"))]
const NO_MATCH_EXIT: i32 = 1;

#[cfg(any(target_os = "macos", target_os = "linux"))]
async fn terminate_unix_process(name: &str) -> Result<bool> {
    let listed: Output = Command::new("pgrep").args(["-x", name]).output().await?;
    if !listed.status.success() {
        return match listed.status.code() {
            Some(NO_MATCH_EXIT) => Ok(false),
            _ => Err(super::Error::Process(format!(
                "could not inspect the {name} process"
            ))),
        };
    }
    let killed = Command::new("pkill").args(["-x", name]).status().await?;
    if killed.success() || killed.code() == Some(NO_MATCH_EXIT) {
        Ok(true)
    } else {
        Err(super::Error::Process(format!(
            "could not terminate the {name} process"
        )))
    }
}

#[cfg(target_os = "macos")]
async fn bootout_agent_host_jobs() -> Result<()> {
    let list = launchctl_output(&["list"]).await?;
    if !list.status.success() {
        return Err(super::Error::Process(
            "could not list launchd jobs for Cursor Glass".into(),
        ));
    }
    let stdout = String::from_utf8_lossy(&list.stdout);
    let labels = agent_host_labels(&stdout);
    if labels.is_empty() {
        return Ok(());
    }
    let domain = gui_domain().await?;
    for label in labels {
        let target = format!("{domain}/{label}");
        match launchctl_output(&["bootout", &target]).await {
            Ok(output) if output.status.success() => {
                tracing::info!(label, "booted out a Cursor Glass agent-host job");
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                tracing::warn!(
                    label,
                    stderr = %stderr.trim(),
                    "could not boot out a Cursor Glass agent-host job"
                );
            }
            Err(error) => tracing::warn!(
                label,
                %error,
                "could not boot out a Cursor Glass agent-host job"
            ),
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
async fn gui_domain() -> Result<String> {
    let output = tokio::time::timeout(LAUNCHCTL_TIMEOUT, Command::new("id").arg("-u").output())
        .await
        .map_err(|_| super::Error::Process("timed out reading the user id".into()))?
        .map_err(|error| super::Error::Process(format!("could not read the user id: {error}")))?;
    if !output.status.success() {
        return Err(super::Error::Process("could not read the user id".into()));
    }
    let uid = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if uid.is_empty() || !uid.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(super::Error::Process("the user id was not a number".into()));
    }
    Ok(format!("gui/{uid}"))
}

#[cfg(target_os = "macos")]
async fn launchctl_output(args: &[&str]) -> Result<Output> {
    tokio::time::timeout(
        LAUNCHCTL_TIMEOUT,
        Command::new("launchctl").args(args).output(),
    )
    .await
    .map_err(|_| super::Error::Process(format!("timed out running launchctl {}", args.join(" "))))?
    .map_err(|error| super::Error::Process(format!("launchctl {}: {error}", args.join(" "))))
}

/// Labels Molten's engine registers with launchd for `grok-agents`.
#[cfg(any(test, target_os = "macos"))]
fn is_agent_host_job_label(label: &str) -> bool {
    let Some((bundle, rest)) = label.split_once(AGENT_HOST_LABEL) else {
        return false;
    };
    if bundle.is_empty() {
        return false;
    }
    let Some((hash, suffix)) = rest.split_once('.') else {
        return false;
    };
    hash.len() == 12 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) && !suffix.is_empty()
}

#[cfg(any(test, target_os = "macos"))]
fn agent_host_labels(list_stdout: &str) -> Vec<String> {
    list_stdout
        .lines()
        .filter_map(|line| line.split_whitespace().nth(2))
        .filter(|label| is_agent_host_job_label(label))
        .map(str::to_owned)
        .collect()
}

#[cfg(windows)]
async fn terminate_platform_cursor() -> Result<bool> {
    let mut list = Command::new("tasklist");
    hide_console(&mut list);
    let processes = list
        .args(["/FI", "IMAGENAME eq Cursor.exe", "/NH", "/FO", "CSV"])
        .output()
        .await?;
    if !processes.status.success() {
        return Err(super::Error::Process(
            "could not inspect the Cursor.exe process".into(),
        ));
    }
    if !String::from_utf8_lossy(&processes.stdout)
        .to_ascii_lowercase()
        .contains("cursor.exe")
    {
        return Ok(false);
    }
    let mut kill = Command::new("taskkill");
    hide_console(&mut kill);
    let killed = kill
        .args(["/F", "/T", "/IM", "Cursor.exe"])
        .status()
        .await?;
    if killed.success() {
        Ok(true)
    } else {
        Err(super::Error::Process(
            "could not terminate the Cursor.exe process".into(),
        ))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
async fn terminate_platform_cursor() -> Result<bool> {
    Err(super::Error::Process(format!(
        "terminating Cursor is unsupported on {}",
        std::env::consts::OS
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_molten_agent_host_launchd_labels() {
        assert!(is_agent_host_job_label(
            "com.todesktop.230313mzl4w4u92.agent-host.a1b2c3d4e5f6.deadbeef"
        ));
        assert!(!is_agent_host_job_label(
            "com.apple.SafariHistoryServiceAgent"
        ));
        assert!(!is_agent_host_job_label(
            "com.todesktop.230313mzl4w4u92.agent-host"
        ));
        assert!(!is_agent_host_job_label(
            "com.todesktop.230313mzl4w4u92.agent-host.nothexenough.x"
        ));
        assert!(!is_agent_host_job_label(
            "com.todesktop.230313mzl4w4u92.agent-host.a1b2c3d4e5f6."
        ));
    }

    #[test]
    fn parses_agent_host_labels_out_of_launchctl_list() {
        let listed = "\
PID	Status	Label
-	0	com.apple.SafariHistoryServiceAgent
4852	0	com.todesktop.230313mzl4w4u92.agent-host.a1b2c3d4e5f6.deadbeef
-	0	com.example.other
";
        assert_eq!(
            agent_host_labels(listed),
            ["com.todesktop.230313mzl4w4u92.agent-host.a1b2c3d4e5f6.deadbeef"]
        );
    }
}
