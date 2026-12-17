//! Enumerate shareable running Windows apps for Private mode, enumerate displays,
//! and track window origins so drawings on a moved window follow it cleanly.

use std::collections::BTreeSet;
use std::path::Path;

use freefall_client_core::protocol::DisplayInfo;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW, MONITORINFOF_PRIMARY};
use windows::core::BOOL;

use crate::winlist;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareableApp {
    pub exe_name: String, // e.g. "notepad"
    pub title: String,    // top window title
    pub pid: u32,
}

/// All connected displays in physical pixel space (main monitor first).
pub fn list_displays() -> Vec<DisplayInfo> {
    let mut found: Vec<(bool, DisplayInfo)> = Vec::new();
    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let out = unsafe { &mut *(lparam.0 as *mut Vec<(bool, DisplayInfo)>) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmon, &mut info).as_bool() } {
            let r = info.rcMonitor;
            let main = (info.dwFlags & MONITORINFOF_PRIMARY) != 0;
            out.push((
                main,
                DisplayInfo {
                    id: (out.len() + 1) as u32,
                    width_pt: (r.right - r.left) as f64,
                    height_pt: (r.bottom - r.top) as f64,
                    scale: 1.0,
                    origin: [r.left as f64, r.top as f64],
                },
            ));
        }
        BOOL(1)
    }
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(cb),
            LPARAM(&mut found as *mut _ as isize),
        );
    }
    found.sort_by_key(|(main, d)| (!*main, d.origin[0] as i32, d.origin[1] as i32));
    found.into_iter().map(|(_, d)| d).collect()
}

/// Visible non-terminal user apps currently open on the desktop.
/// The same apps, front-most first (the order Windows lists its windows in).
pub fn shareable_apps_front_first() -> Vec<ShareableApp> {
    let windows = crate::win::probe::windows();
    let own_pid = std::process::id();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (hwnd, info) in windows {
        if !info.on_screen || info.owner.pid == own_pid {
            continue;
        }
        // A real app window has a title and some size; the hidden helper
        // windows of Windows services (svchost and the like) have neither.
        let titled = unsafe { GetWindowTextLengthW(HWND(hwnd as *mut core::ffi::c_void)) } > 0;
        if !titled || info.rect[2] < 160.0 || info.rect[3] < 100.0 {
            continue;
        }
        let Some(path) = crate::win::probe::image_path(info.owner.pid) else {
            continue;
        };
        let exe = Path::new(&path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if exe.is_empty() || winlist::exe_matches(&path, "WindowsTerminal") {
            continue;
        }
        let lower = exe.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "shellexperiencehost" | "searchhost" | "startmenuexperiencehost" | "textinputhost" | "lockapp"
                | "svchost" | "dwm" | "ctfmon" | "sihost" | "taskhostw" | "runtimebroker" | "conhost"
        ) {
            continue;
        }
        if seen.insert(lower) {
            let mut buf = [0u16; 160];
            let len = unsafe { GetWindowTextW(HWND(hwnd as *mut core::ffi::c_void), &mut buf) }.max(0) as usize;
            out.push(ShareableApp {
                exe_name: exe.clone(),
                title: String::from_utf16_lossy(&buf[..len.min(buf.len())]),
                pid: info.owner.pid,
            });
        }
    }
    out
}

/// Visible non-terminal user apps currently open on the desktop, by name.
pub fn list_shareable_apps() -> Vec<ShareableApp> {
    let mut out = shareable_apps_front_first();
    out.sort_by(|a, b| a.exe_name.to_ascii_lowercase().cmp(&b.exe_name.to_ascii_lowercase()));
    out
}

/// Current `[x, y]` origin of a window HWND, or `None` if closed/minimized.
pub fn window_origin(hwnd_raw: isize) -> Option<[f64; 2]> {
    let windows = crate::win::probe::windows();
    windows
        .into_iter()
        .find(|(hwnd, _)| *hwnd == hwnd_raw)
        .map(|(_, info)| [info.rect[0], info.rect[1]])
}
