//! Game detection (running processes) and the optional Windows notification beep.
//! Windows uses a light Toolhelp snapshot; Linux uses /proc for local testing.

use crate::discord::Command;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

const POLL_INTERVAL: Duration = Duration::from_secs(4);

/// Sorted, unique list of running executable names (for example `RobloxPlayerBeta.exe`).
pub fn running_apps() -> Vec<String> {
    #[cfg(windows)]
    {
        windows_running_apps()
    }
    #[cfg(target_os = "linux")]
    {
        linux_running_apps()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn windows_running_apps() -> Vec<String> {
    use std::collections::BTreeSet;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };

    let mut names = BTreeSet::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&ch| ch == 0)
                    .unwrap_or(entry.szExeFile.len());
                if end > 0 {
                    let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                    if !name.is_empty() {
                        names.insert(name);
                    }
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    names.into_iter().collect()
}

#[cfg(target_os = "linux")]
fn linux_running_apps() -> Vec<String> {
    use std::collections::BTreeSet;
    let mut names = BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.to_string_lossy().chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let path = entry.path();
            // /proc/<pid>/exe is a symlink to the real executable.
            if let Ok(target) = std::fs::read_link(path.join("exe")) {
                if let Some(file) = target.file_name() {
                    names.insert(file.to_string_lossy().to_string());
                }
            }
        }
    }
    names.into_iter().collect()
}

/// Starts one small background thread that checks running apps every few
/// seconds and tells the network worker when the list changes.
pub fn spawn_detector(tx: UnboundedSender<Command>, ctx: eframe::egui::Context) {
    let _ = std::thread::Builder::new()
        .name("azure-game-detector".to_string())
        .spawn(move || {
            let mut last: Vec<String> = Vec::new();
            loop {
                let mut apps = running_apps();
                apps.sort_by_key(|name| name.to_ascii_lowercase());
                apps.dedup_by_key(|name| name.to_ascii_lowercase());
                if apps != last {
                    last = apps.clone();
                    if tx.send(Command::RunningApps(apps)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
                std::thread::sleep(POLL_INTERVAL);
            }
        });
}

/// Short system sound for new unread messages. Optional, controlled in Settings.
pub fn play_notification_sound() {
    #[cfg(windows)]
    unsafe {
        // MB_ICONASTERISK (0x40): uses the user's chosen Windows sound.
        windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(0x0000_0040);
    }
    #[cfg(not(windows))]
    {
        eprint!("\x07");
    }
}
