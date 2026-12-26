//! What the launcher asks the system about: free memory and the game's window.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const LOOK_AGAIN: Duration = Duration::from_millis(300);

/// Memory other programs do not use, in megabytes. `None` if the system does not tell.
pub fn free_memory_mb() -> Option<u64> {
    #[cfg(windows)]
    let bytes = winsafe::GlobalMemoryStatusEx().ok()?.ullAvailPhys;
    #[cfg(not(windows))]
    let bytes = {
        let raw = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = raw.lines().find_map(|line| line.strip_prefix("MemAvailable:"))?;
        line.trim().trim_end_matches(" kB").parse::<u64>().ok()? * 1024
    };
    Some(bytes / (1024 * 1024))
}

/// Room for the game in a maximized window. Older versions start with it, because they do not
/// notice when their window grows while they are loading.
pub(crate) fn maximized_size() -> Option<(u32, u32)> {
    #[cfg(windows)]
    {
        use winsafe::{GetSystemMetrics, co::SM};
        let [width, height] = [SM::CXFULLSCREEN, SM::CYFULLSCREEN].map(GetSystemMetrics);
        u32::try_from(width).ok().zip(u32::try_from(height).ok()).filter(|(width, _)| *width > 0)
    }
    #[cfg(not(windows))]
    None
}

/// Wait until a process shows its window, and maximize it if wanted. Returns `false` if the
/// process ends before.
pub(crate) fn wait_for_window(pid: u32, maximize: bool, ended: &Arc<AtomicBool>) -> bool {
    while !ended.load(Ordering::Relaxed) {
        if find_window(pid, maximize) {
            return !ended.load(Ordering::Relaxed);
        }
        std::thread::sleep(LOOK_AGAIN);
    }
    false
}

#[cfg(windows)]
fn find_window(pid: u32, maximize: bool) -> bool {
    let mut found = false;
    let _ = winsafe::EnumWindows(|window| {
        let is_it = window.GetWindowThreadProcessId().1 == pid
            && window.IsWindowVisible()
            && window.GetWindowText().is_ok_and(|title| !title.is_empty());
        if is_it {
            found = true;
            if maximize {
                window.ShowWindow(winsafe::co::SW::SHOWMAXIMIZED);
            }
        }
        !is_it
    });
    found
}

/// Other systems do not tell which windows a process has. Minecraft needs a moment to open one.
#[cfg(not(windows))]
fn find_window(_: u32, _: bool) -> bool {
    std::thread::sleep(Duration::from_secs(8));
    true
}
