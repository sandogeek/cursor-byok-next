//! Quits Cursor and Glass's agent-host daemon so a fresh proxy env applies.
//!
//! This is an accelerator, never a requirement: a failed probe or kill is
//! reported as `false` and takeover continues, because Cursor reads the
//! setting again the next time it starts. On macOS, Molten's `grok-agents`
//! daemon is launchd-managed and must be booted out after Cursor (and its
//! engine) are gone, or the engine would kickstart it with the old environment.
//! On Windows, Molten's relay launches a detached `helpers\node.exe` daemon
//! with `--process-title grok-agents` that outlives `taskkill /T /IM Cursor.exe`.

#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::Output;
use std::{path::PathBuf, time::Duration};

use super::Result;
use tokio::process::Command;

/// Maximum time to wait for Cursor to finish exiting before relaunching it
/// with fresh environment variables.
const EXIT_WAIT_TIMEOUT: Duration = Duration::from_secs(4);
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Outcome of terminating Cursor before a scoped relaunch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TerminatedCursor {
    pub(super) was_running: bool,
    pub(super) executable: Option<PathBuf>,
}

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
    terminate_cursor_for_relaunch()
        .await
        .map(|outcome| outcome.was_running)
}

/// Ends Cursor and Glass's daemon, returning whether Cursor was running and
/// the executable path observed before termination so callers can relaunch it.
pub(super) async fn terminate_cursor_for_relaunch() -> Result<TerminatedCursor> {
    terminate_platform_cursor().await
}

/// Whether a process with `pid` is currently alive on this OS.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Whether a process with `pid` is currently alive on Windows.
#[cfg(windows)]
pub(super) fn is_pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::GetExitCodeProcess;

    const STILL_ACTIVE: u32 = 259;

    if pid == 0 {
        return false;
    }
    let Some(handle) = WinHandle::open_query(pid) else {
        return false;
    };
    let mut exit_code: u32 = 0;
    // SAFETY: `handle.0` was opened with `PROCESS_QUERY_LIMITED_INFORMATION`
    // and `exit_code` is a valid writable `u32`.
    unsafe { GetExitCodeProcess(handle.0, &raw mut exit_code) != 0 && exit_code == STILL_ACTIVE }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(super) fn is_pid_alive(_pid: u32) -> bool {
    false
}

#[cfg(target_os = "macos")]
async fn terminate_platform_cursor() -> Result<TerminatedCursor> {
    let executable = running_macos_cursor_executable().await;
    // Cursor's engine utilityProcess must die before bootout, or it will
    // kickstart grok-agents again with the environment it already has.
    let cursor = terminate_unix_process("Cursor").await;
    if matches!(cursor, Ok(true)) {
        wait_for_unix_exit("Cursor").await;
    }
    if let Err(error) = bootout_agent_host_jobs().await {
        tracing::warn!(%error, "could not boot out Cursor Glass agent-host jobs");
    }
    match terminate_unix_process(GROK_AGENTS).await {
        Ok(true) => tracing::info!("quit grok-agents so the proxy env applies"),
        Ok(false) => {}
        Err(error) => tracing::warn!(%error, "could not quit grok-agents"),
    }
    cursor.map(|was_running| TerminatedCursor {
        was_running,
        executable,
    })
}

#[cfg(target_os = "macos")]
async fn running_macos_cursor_executable() -> Option<PathBuf> {
    let output = Command::new("pgrep")
        .args(["-x", "Cursor"])
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let pid = line.trim();
        if pid.is_empty() {
            continue;
        }
        let comm = Command::new("ps")
            .args(["-o", "comm=", "-p", pid])
            .output()
            .await
            .ok()?;
        if !comm.status.success() {
            continue;
        }
        let path = String::from_utf8_lossy(&comm.stdout).trim().to_owned();
        if path.ends_with(".app/Contents/MacOS/Cursor") {
            let candidate = PathBuf::from(path);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
async fn terminate_platform_cursor() -> Result<TerminatedCursor> {
    let executable = running_linux_cursor_executable().await;
    let lower = terminate_unix_process("cursor").await?;
    let upper = terminate_unix_process("Cursor").await?;
    let was_running = lower || upper;
    if was_running {
        wait_for_unix_exit("cursor").await;
        wait_for_unix_exit("Cursor").await;
    }
    match terminate_unix_process("grok-agents").await {
        Ok(true) => tracing::info!("quit grok-agents so the proxy env applies"),
        Ok(false) => {}
        Err(error) => tracing::warn!(%error, "could not quit grok-agents"),
    }
    Ok(TerminatedCursor {
        was_running,
        executable,
    })
}

#[cfg(target_os = "linux")]
async fn running_linux_cursor_executable() -> Option<PathBuf> {
    for name in ["cursor", "Cursor"] {
        let Ok(output) = Command::new("pgrep").args(["-x", name]).output().await else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let pid = line.trim();
            if pid.is_empty() {
                continue;
            }
            if let Ok(path) = std::fs::read_link(format!("/proc/{pid}/exe"))
                && path.is_file()
            {
                return Some(path);
            }
        }
    }
    None
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
async fn wait_for_unix_exit(name: &str) {
    let deadline = tokio::time::Instant::now() + EXIT_WAIT_TIMEOUT;
    while tokio::time::Instant::now() < deadline {
        let alive = Command::new("pgrep")
            .args(["-x", name])
            .output()
            .await
            .is_ok_and(|out| out.status.success());
        if !alive {
            return;
        }
        tokio::time::sleep(EXIT_POLL_INTERVAL).await;
    }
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
async fn terminate_platform_cursor() -> Result<TerminatedCursor> {
    let executable = tokio::task::spawn_blocking(running_windows_cursor_executable)
        .await
        .ok()
        .flatten();
    // Cursor's engine utilityProcess must die before the detached Glass daemon,
    // or engine.cjs can respawn it with the environment it already holds.
    let cursor = terminate_windows_cursor_exe().await;
    if matches!(cursor, Ok(true)) {
        wait_for_windows_cursor_exit().await;
    }
    match tokio::task::spawn_blocking(terminate_windows_glass_daemons).await {
        Ok(Ok(0)) => {}
        Ok(Ok(count)) => {
            tracing::info!(count, "quit Cursor Glass daemon so the proxy env applies");
        }
        Ok(Err(error)) => {
            tracing::warn!(%error, "could not quit Cursor Glass daemon");
        }
        Err(error) => {
            tracing::warn!(%error, "Cursor Glass daemon cleanup task failed");
        }
    }
    cursor.map(|was_running| TerminatedCursor {
        was_running,
        executable,
    })
}

#[cfg(windows)]
fn running_windows_cursor_executable() -> Option<PathBuf> {
    use std::mem::size_of;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: `TH32CS_SNAPPROCESS` with PID 0 takes a read-only process snapshot.
    let snapshot_raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot_raw == INVALID_HANDLE_VALUE {
        return None;
    }
    let snapshot = WinHandle(snapshot_raw);

    // SAFETY: `PROCESSENTRY32W` is a plain Win32 C struct initialized with `dwSize` below.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = u32::try_from(size_of::<PROCESSENTRY32W>()).ok()?;

    // SAFETY: `snapshot.0` is a valid snapshot handle and `entry.dwSize` is initialized.
    let mut has_next = unsafe { Process32FirstW(snapshot.0, &raw mut entry) } != 0;
    while has_next {
        let exe_name = decode_wide_z(&entry.szExeFile);
        if exe_name.eq_ignore_ascii_case("cursor.exe")
            && let Some(handle) = WinHandle::open_query(entry.th32ProcessID)
            && let Some(path) = query_process_image_path(&handle)
        {
            let candidate = PathBuf::from(path);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        // SAFETY: `snapshot.0` and `entry` remain valid for the snapshot iteration.
        has_next = unsafe { Process32NextW(snapshot.0, &raw mut entry) } != 0;
    }
    None
}

#[cfg(windows)]
async fn wait_for_windows_cursor_exit() {
    let deadline = tokio::time::Instant::now() + EXIT_WAIT_TIMEOUT;
    while tokio::time::Instant::now() < deadline {
        let mut list = Command::new("tasklist");
        hide_console(&mut list);
        let alive = list
            .args(["/FI", "IMAGENAME eq Cursor.exe", "/NH", "/FO", "CSV"])
            .output()
            .await
            .is_ok_and(|out| {
                out.status.success()
                    && String::from_utf8_lossy(&out.stdout)
                        .to_ascii_lowercase()
                        .contains("cursor.exe")
            });
        if !alive {
            return;
        }
        tokio::time::sleep(EXIT_POLL_INTERVAL).await;
    }
}

#[cfg(windows)]
async fn terminate_windows_cursor_exe() -> Result<bool> {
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

#[cfg(windows)]
fn terminate_windows_glass_daemons() -> Result<usize> {
    use std::{mem::size_of, ptr};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: `TH32CS_SNAPPROCESS` with PID 0 takes a read-only process snapshot.
    let snapshot_raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot_raw == INVALID_HANDLE_VALUE {
        return Err(super::Error::Process(format!(
            "could not snapshot Windows processes: {}",
            std::io::Error::last_os_error()
        )));
    }
    let snapshot = WinHandle(snapshot_raw);

    // SAFETY: `PROCESSENTRY32W` is a plain Win32 C struct initialized with `dwSize` below.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = u32::try_from(size_of::<PROCESSENTRY32W>())
        .map_err(|_| super::Error::Process("PROCESSENTRY32W size overflow".into()))?;

    // SAFETY: `snapshot.0` is a valid snapshot handle and `entry.dwSize` is initialized.
    let mut has_next = unsafe { Process32FirstW(snapshot.0, &raw mut entry) } != 0;
    let self_pid = std::process::id();
    let mut pids = Vec::new();
    while has_next {
        let pid = entry.th32ProcessID;
        if pid != 0 && pid != self_pid {
            let exe_name = decode_wide_z(&entry.szExeFile);
            if should_terminate_windows_pid(pid, &exe_name) {
                pids.push(pid);
            }
        }
        // SAFETY: `snapshot.0` and `entry` remain valid for the snapshot iteration.
        has_next = unsafe { Process32NextW(snapshot.0, &raw mut entry) } != 0;
    }

    let mut terminated = 0;
    for pid in pids {
        if terminate_windows_pid(pid) {
            terminated += 1;
        }
    }
    let _ = ptr::null::<u8>();
    Ok(terminated)
}

#[cfg(windows)]
fn should_terminate_windows_pid(pid: u32, exe_name: &str) -> bool {
    if exe_name.eq_ignore_ascii_case("grok-agents.exe") {
        return true;
    }
    if !exe_name.eq_ignore_ascii_case("node.exe") && !exe_name.eq_ignore_ascii_case("cursor.exe") {
        return false;
    }
    let Some(handle) = WinHandle::open_query(pid) else {
        return false;
    };
    let image_path = query_process_image_path(&handle);
    let cmdline = query_process_cmdline(&handle);
    should_terminate_windows_candidate(exe_name, image_path.as_deref(), cmdline.as_deref())
}

#[cfg(windows)]
fn terminate_windows_pid(pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};

    // SAFETY: requesting `PROCESS_TERMINATE` on a matched Glass daemon PID.
    let raw = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if raw.is_null() {
        return false;
    }
    let handle = WinHandle(raw);
    // SAFETY: `handle.0` was opened with `PROCESS_TERMINATE`.
    unsafe { TerminateProcess(handle.0, 1) != 0 }
}

#[cfg(windows)]
fn query_process_image_path(handle: &WinHandle) -> Option<String> {
    use windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
    use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;

    let mut capacity = 1024usize;
    for _ in 0..4 {
        let mut buf = vec![0u16; capacity];
        let mut len = u32::try_from(buf.len()).ok()?;
        // SAFETY: `handle.0` has `PROCESS_QUERY_LIMITED_INFORMATION` and `buf` holds `len` u16s.
        let ok = unsafe { QueryFullProcessImageNameW(handle.0, 0, buf.as_mut_ptr(), &raw mut len) };
        if ok != 0 {
            let written = usize::try_from(len).ok()?.min(buf.len());
            return Some(String::from_utf16_lossy(&buf[..written]));
        }
        if std::io::Error::last_os_error().raw_os_error()
            != i32::try_from(ERROR_INSUFFICIENT_BUFFER).ok()
        {
            return None;
        }
        capacity = capacity.saturating_mul(2).min(32_768);
    }
    None
}

#[cfg(windows)]
fn query_process_cmdline(handle: &WinHandle) -> Option<String> {
    use std::{mem::size_of, ptr, slice};
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::{
        STATUS_BUFFER_TOO_SMALL, STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING,
    };

    let mut words = vec![0usize; 512];
    for _ in 0..4 {
        let byte_cap = u32::try_from(std::mem::size_of_val(words.as_slice())).ok()?;
        let mut needed: u32 = 0;
        // SAFETY: `handle.0` is open for limited query and `words` is a writable
        // pointer-aligned buffer of `byte_cap` bytes.
        let status = unsafe {
            NtQueryInformationProcess(
                handle.0,
                ProcessCommandLineInformation,
                words.as_mut_ptr().cast(),
                byte_cap,
                &raw mut needed,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH || status == STATUS_BUFFER_TOO_SMALL {
            let needed_words = usize::try_from(needed).ok()?.div_ceil(size_of::<usize>());
            words.resize(needed_words.max(words.len()), 0);
            continue;
        }
        if status < 0 {
            return None;
        }
        if usize::try_from(needed).ok()? < size_of::<UNICODE_STRING>() {
            return None;
        }
        // SAFETY: `words` is pointer-aligned and holds at least one initialized `UNICODE_STRING`.
        let unicode = unsafe { ptr::read(words.as_ptr().cast::<UNICODE_STRING>()) };
        let byte_len = usize::from(unicode.Length);
        if byte_len == 0 || unicode.Buffer.is_null() || !unicode.Buffer.is_aligned() {
            return None;
        }
        let buf_start = words.as_ptr().addr();
        let buf_end = buf_start.checked_add(std::mem::size_of_val(words.as_slice()))?;
        let str_start = unicode.Buffer.addr();
        let str_end = str_start.checked_add(byte_len)?;
        if str_start < buf_start || str_end > buf_end {
            return None;
        }
        // SAFETY: `unicode.Buffer` is aligned, non-null, and validated to lie within `words`.
        let units = unsafe { slice::from_raw_parts(unicode.Buffer, byte_len / 2) };
        return Some(String::from_utf16_lossy(units));
    }
    None
}

#[cfg(windows)]
fn decode_wide_z(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

#[cfg(windows)]
struct WinHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl WinHandle {
    fn open_query(pid: u32) -> Option<Self> {
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };

        // SAFETY: opening an existing PID with `PROCESS_QUERY_LIMITED_INFORMATION`.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        (!raw.is_null()).then_some(Self(raw))
    }
}

#[cfg(windows)]
impl Drop for WinHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned Win32 handle closed once on drop.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
        }
    }
}

#[cfg(any(test, windows))]
fn should_terminate_windows_candidate(
    exe_name: &str,
    image_path: Option<&str>,
    cmdline: Option<&str>,
) -> bool {
    if exe_name.eq_ignore_ascii_case("grok-agents.exe") {
        return true;
    }
    if let Some(cmdline) = cmdline {
        return is_windows_glass_daemon_cmdline(cmdline);
    }
    exe_name.eq_ignore_ascii_case("node.exe") && image_path.is_some_and(is_cursor_helper_node_path)
}

#[cfg(any(test, windows))]
fn is_cursor_helper_node_path(path: &str) -> bool {
    path.to_ascii_lowercase()
        .replace('/', "\\")
        .ends_with("\\resources\\app\\resources\\helpers\\node.exe")
}

#[cfg(any(test, windows))]
fn is_windows_glass_daemon_cmdline(cmdline: &str) -> bool {
    let normalized = cmdline.to_ascii_lowercase().replace('\\', "/");
    let has_daemon_flags = normalized.contains("--listen")
        && normalized.contains("--blobs-dir")
        && normalized.contains("--agents-dir");
    let has_grok_title = [
        "--process-title grok-agents",
        "--process-title \"grok-agents\"",
        "--process-title=grok-agents",
        "--process-title=\"grok-agents\"",
    ]
    .iter()
    .any(|flag| normalized.contains(flag));
    if has_grok_title && (has_daemon_flags || normalized.contains("daemon.cjs")) {
        return true;
    }
    has_daemon_flags
        && (normalized.contains("agent-host-daemon/dist/bin/daemon.cjs")
            || normalized.contains("daemon-watchdog.cjs"))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
async fn terminate_platform_cursor() -> Result<TerminatedCursor> {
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

    #[test]
    fn recognises_windows_glass_daemon_processes() {
        let helper_node = r"C:\Users\Administrator\AppData\Local\Programs\cursor\resources\app\resources\helpers\node.exe";
        let detached_relay = concat!(
            r#""C:\Users\Administrator\AppData\Local\Programs\cursor\resources\app\resources\helpers\node.exe" "#,
            r#"--disable-sigusr1 "#,
            r#""C:\Users\Administrator\AppData\Local\Programs\cursor\resources\app\node_modules\@anysphere\agent-host-daemon\dist\bin\daemon.cjs" "#,
            r#"--listen unix://\\.\pipe\cursor-agent-host --blobs-dir C:\blobs --agents-dir C:\agents "#,
            r#"--no-client-exit-after-ms 60000 --unattended-limit-ms 0 --process-title grok-agents"#
        );
        assert!(should_terminate_windows_candidate(
            "node.exe",
            Some(helper_node),
            Some(detached_relay),
        ));

        let transient_relay = concat!(
            r#""C:\Program Files\cursor\resources\app\resources\helpers\node.exe" -e "require(...)" -- "#,
            r#"--disable-sigusr1 C:\custom\daemon.cjs --listen unix://\\.\pipe\x --blobs-dir C:\b --agents-dir C:\a --process-title grok-agents"#
        );
        assert!(should_terminate_windows_candidate(
            "node.exe",
            Some(r"C:\Program Files\cursor\resources\app\resources\helpers\node.exe"),
            Some(transient_relay),
        ));

        let child_watchdog = concat!(
            r#""C:\Program Files\cursor\Cursor.exe" "#,
            r#""C:\Program Files\cursor\resources\app\daemon-watchdog.cjs" "#,
            r#""C:\custom\daemon.cjs" --listen unix://\\.\pipe\x --blobs-dir C:\b --agents-dir C:\a"#
        );
        assert!(should_terminate_windows_candidate(
            "Cursor.exe",
            Some(r"C:\Program Files\cursor\Cursor.exe"),
            Some(child_watchdog),
        ));

        assert!(!should_terminate_windows_candidate(
            "node.exe",
            Some(r"C:\Program Files\nodejs\node.exe"),
            Some(r#""C:\Program Files\nodejs\node.exe" server.js --listen 3000"#),
        ));
        assert!(!should_terminate_windows_candidate(
            "node.exe",
            Some(r"C:\Program Files\nodejs\node.exe"),
            None,
        ));
        assert!(should_terminate_windows_candidate(
            "node.exe",
            Some(helper_node),
            None,
        ));
        assert!(should_terminate_windows_candidate(
            "grok-agents.exe",
            None,
            None,
        ));
    }
}
