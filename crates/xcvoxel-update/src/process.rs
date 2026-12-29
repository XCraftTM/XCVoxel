//! Terminates running launcher and companion CLI/MCP processes before replacing binaries.
//!
//! Only processes belonging to XCVoxel's own executables in the installation being updated are
//! touched; running Minecraft (Java) processes and the current updater process are never killed.

use std::fs;
use std::path::Path;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use std::time::Duration;

#[cfg(windows)]
const LAUNCHER_BINARIES: &[&str] = &["xcvoxel.exe", "xcvoxel-cli.exe"];
#[cfg(not(windows))]
const LAUNCHER_BINARIES: &[&str] = &["xcvoxel", "xcvoxel-cli"];

/// Stop all other running XCVoxel processes (`xcvoxel`, `xcvoxel-cli`, or `.old0`..`.old9`)
/// whose executable resides directly inside `folder`.
pub(crate) fn stop_in_folder(folder: &Path) {
    #[cfg(windows)]
    stop_in_folder_windows(folder);
    #[cfg(target_os = "linux")]
    stop_in_folder_linux(folder);
    #[cfg(target_os = "macos")]
    stop_in_folder_macos(folder);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let _ = folder;
}

/// Stop all other running XCVoxel processes launched from the given Linux AppImage.
pub(crate) fn stop_app_image(app_image: &Path) {
    #[cfg(target_os = "linux")]
    stop_app_image_linux(app_image);
    #[cfg(not(target_os = "linux"))]
    let _ = app_image;
}

/// Whether `name` is one of XCVoxel's own binaries (or an `.old0`..`.old9` leftover of one).
pub(crate) fn is_launcher_binary_name(name: &str) -> bool {
    let base = strip_old_suffix(name);
    #[cfg(windows)]
    {
        LAUNCHER_BINARIES.iter().any(|candidate| base.eq_ignore_ascii_case(candidate))
    }
    #[cfg(not(windows))]
    {
        LAUNCHER_BINARIES.contains(&base)
    }
}

fn strip_old_suffix(name: &str) -> &str {
    match name.rsplit_once(".old") {
        Some((base, digit)) if digit.len() == 1 && digit.bytes().all(|c| c.is_ascii_digit()) => {
            base
        }
        _ => name,
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        return paths_equal(&ca, &cb);
    }
    paths_equal(a, b)
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        normalize_windows_path(a) == normalize_windows_path(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

#[cfg(windows)]
fn normalize_windows_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

#[cfg(windows)]
fn stop_in_folder_windows(folder: &Path) {
    let current_pid = std::process::id();
    let mut killed_any = false;
    for _ in 0..2 {
        let killed_pass = kill_matching_windows(folder, current_pid);
        killed_any |= killed_pass;
        if !killed_pass {
            break;
        }
    }
    if killed_any {
        // Give Windows a brief moment to release executable image locks after exit.
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[cfg(windows)]
fn kill_matching_windows(folder: &Path, current_pid: u32) -> bool {
    use winsafe::{HPROCESS, HPROCESSLIST, co};

    let Ok(mut snapshot) = HPROCESSLIST::CreateToolhelp32Snapshot(co::TH32CS::SNAPPROCESS, None)
    else {
        return false;
    };
    let mut killed = false;
    for entry in snapshot.iter_processes().flatten() {
        let pid = entry.th32ProcessID;
        if pid == 0 || pid == current_pid {
            continue;
        }
        let exe_name = entry.szExeFile();
        if !is_launcher_binary_name(&exe_name) {
            continue;
        }
        let access = co::PROCESS::QUERY_LIMITED_INFORMATION
            | co::PROCESS::TERMINATE
            | co::PROCESS::SYNCHRONIZE;
        let Ok(process) = HPROCESS::OpenProcess(access, false, pid) else {
            continue;
        };
        let Ok(image_path) = process.QueryFullProcessImageName(co::PROCESS_NAME::WIN32) else {
            continue;
        };
        let Some(dir) = Path::new(&image_path).parent() else {
            continue;
        };
        if !same_path(dir, folder) {
            continue;
        }
        if process.TerminateProcess(1).is_ok() {
            let _ = process.WaitForSingleObject(Some(3_000));
            killed = true;
        }
    }
    killed
}

#[cfg(target_os = "linux")]
fn stop_in_folder_linux(folder: &Path) {
    let current_pid = std::process::id();
    let pids = find_linux_pids(current_pid, |_pid, exe| {
        exe.parent().is_some_and(|dir| same_path(dir, folder))
    });
    terminate_unix_pids(&pids);
}

#[cfg(target_os = "linux")]
fn stop_app_image_linux(app_image: &Path) {
    let current_pid = std::process::id();
    let pids = find_linux_pids(current_pid, |pid, _exe| {
        linux_process_app_image(pid).is_some_and(|value| same_path(Path::new(&value), app_image))
    });
    terminate_unix_pids(&pids);
}

#[cfg(target_os = "linux")]
fn find_linux_pids(current_pid: u32, predicate: impl Fn(u32, &Path) -> bool) -> Vec<u32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut pids = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        if pid == 0 || pid == current_pid {
            continue;
        }
        let Ok(raw_exe) = fs::read_link(entry.path().join("exe")) else {
            continue;
        };
        let exe_text = raw_exe.to_string_lossy();
        let cleaned = exe_text.strip_suffix(" (deleted)").unwrap_or(&exe_text);
        let exe = Path::new(cleaned);
        let Some(name) = exe.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_launcher_binary_name(name) {
            continue;
        }
        if predicate(pid, exe) {
            pids.push(pid);
        }
    }
    pids
}

#[cfg(target_os = "linux")]
fn linux_process_app_image(pid: u32) -> Option<String> {
    let bytes = fs::read(format!("/proc/{pid}/environ")).ok()?;
    for entry in bytes.split(|&b| b == 0) {
        if let Some(value) = entry.strip_prefix(b"APPIMAGE=") {
            return String::from_utf8(value.to_vec()).ok();
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn stop_in_folder_macos(folder: &Path) {
    use std::process::Command;

    let current_pid = std::process::id();
    let Ok(output) = Command::new("/bin/ps").args(["-axo", "pid=,comm="]).output() else {
        return;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut pids = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        let Some((pid_str, comm)) = trimmed.split_once(char::is_whitespace) else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        if pid == 0 || pid == current_pid {
            continue;
        }
        let exe = Path::new(comm.trim());
        let Some(name) = exe.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_launcher_binary_name(name) {
            continue;
        }
        if exe.parent().is_some_and(|dir| same_path(dir, folder)) {
            pids.push(pid);
        }
    }
    terminate_unix_pids(&pids);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn terminate_unix_pids(pids: &[u32]) {
    use std::process::{Command, Stdio};

    if pids.is_empty() {
        return;
    }
    let send = |signal: &str, targets: &[u32]| {
        for pid in targets {
            let _ = Command::new("/bin/kill")
                .args([signal, &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    };
    let is_alive = |pid: u32| -> bool {
        Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };

    send("-TERM", pids);
    let mut remaining: Vec<u32> = pids.to_vec();
    for _ in 0..15 {
        remaining.retain(|&pid| is_alive(pid));
        if remaining.is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    send("-KILL", &remaining);
    for _ in 0..5 {
        remaining.retain(|&pid| is_alive(pid));
        if remaining.is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_launcher_binaries_and_old_slots() {
        if cfg!(windows) {
            assert!(is_launcher_binary_name("xcvoxel.exe"));
            assert!(is_launcher_binary_name("xcvoxel-cli.exe"));
            assert!(is_launcher_binary_name("XCVoxel-CLI.EXE"));
            assert!(is_launcher_binary_name("xcvoxel-cli.exe.old0"));
            assert!(is_launcher_binary_name("xcvoxel.exe.old9"));
            assert!(!is_launcher_binary_name("xcvoxel-cli.exe.old"));
            assert!(!is_launcher_binary_name("xcvoxel-cli.exe.old10"));
            assert!(!is_launcher_binary_name("javaw.exe"));
            assert!(!is_launcher_binary_name("java.exe"));
            assert!(!is_launcher_binary_name("xcvoxel-other.exe"));
        } else {
            assert!(is_launcher_binary_name("xcvoxel"));
            assert!(is_launcher_binary_name("xcvoxel-cli"));
            assert!(is_launcher_binary_name("xcvoxel-cli.old0"));
            assert!(!is_launcher_binary_name("xcvoxel-cli.old"));
            assert!(!is_launcher_binary_name("java"));
            assert!(!is_launcher_binary_name("xcvoxel-other"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_comparison_ignores_case_and_verbatim_prefix() {
        assert!(same_path(
            Path::new(r"\\?\C:\Users\Test\XCVoxel\"),
            Path::new("c:/users/test/xcvoxel")
        ));
        assert!(!same_path(Path::new(r"C:\Users\Test\XCVoxel"), Path::new(r"C:\Users\Test\Other")));
    }
}
