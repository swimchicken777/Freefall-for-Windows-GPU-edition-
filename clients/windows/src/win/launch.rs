//! `open "Name"`: start or switch to an app, open a folder or a link, without
//! going through Start search and a Return key (which the brain's safety gate
//! has to ask about, because it cannot tell what Return would press).
//!
//! Resolution, first match wins:
//! 1. a web or mail link (`https:`, `http:`, `mailto:`), handed to the shell;
//! 2. a known folder name (Downloads, Documents, Desktop, ...);
//! 3. a Start menu shortcut whose name matches;
//! 4. a short alias for apps that have no shortcut (Settings, Calculator);
//! 5. the bare name itself (`notepad`), which the shell resolves through
//!    App Paths and PATH.
//!
//! Nothing here runs a path or a command line the model wrote: a name with a
//! path separator, a drive, an extension list or arguments is refused.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SW_RESTORE, SW_SHOWNORMAL,
    SetForegroundWindow, ShowWindow,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::probe;
use crate::winlist;

const FOLDERS: [(&str, &str); 7] = [
    ("downloads", "shell:Downloads"),
    ("documents", "shell:Personal"),
    ("desktop", "shell:Desktop"),
    ("pictures", "shell:My Pictures"),
    ("music", "shell:My Music"),
    ("videos", "shell:My Video"),
    ("recycle bin", "shell:RecycleBinFolder"),
];

/// Apps with no Start menu shortcut file (Store apps) or a different
/// executable name.
const ALIASES: [(&str, &str); 17] = [
    ("visual studio code", "code.exe"),
    ("vs code", "code.exe"),
    ("excel", "excel.exe"),
    ("settings", "ms-settings:"),
    ("calculator", "calc.exe"),
    ("file explorer", "explorer.exe"),
    ("explorer", "explorer.exe"),
    ("paint", "mspaint.exe"),
    ("edge", "msedge.exe"),
    ("microsoft edge", "msedge.exe"),
    ("chrome", "chrome.exe"),
    ("google chrome", "chrome.exe"),
    ("terminal", "wt.exe"),
    ("windows terminal", "wt.exe"),
    ("command prompt", "cmd.exe"),
    ("word", "winword.exe"),
    ("task manager", "taskmgr.exe"),
];

fn shell_open(target: &str) -> Result<(), String> {
    let file = HSTRING::from(target);
    // SAFETY: plain ShellExecuteW "open" with no parameters or directory.
    let code = unsafe { ShellExecuteW(None, w!("open"), &file, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) }.0 as isize;
    if code > 32 { Ok(()) } else { Err(format!("open_failed: the system could not open it (code {code})")) }
}

fn is_link(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["https://", "http://", "mailto:"].iter().any(|p| lower.starts_with(p)) && !name.chars().any(char::is_whitespace)
}

/// A bare app name: letters, digits, spaces and a few marks; no path, no
/// drive, no arguments.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 80
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '+' | '.' | '\'' | '&' | '(' | ')'))
        && !name.contains("..")
}

fn start_menu_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(p) = std::env::var_os("APPDATA") {
        roots.push(Path::new(&p).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(p) = std::env::var_os("ProgramData") {
        roots.push(Path::new(&p).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    roots
}

fn collect_shortcuts(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        if path.is_dir() {
            if depth < 4 {
                collect_shortcuts(&path, depth + 1, out);
            }
        } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
            out.push(path);
        }
    }
}

/// The best Start menu shortcut for `want` (lowercase): an exact name, else
/// the shortest name that starts with it, else the shortest that contains it
/// as a whole word. Uninstallers and help links never match.
fn pick_shortcut(want: &str, shortcuts: &[PathBuf]) -> Option<PathBuf> {
    let mut best: Option<(u8, usize, &PathBuf)> = None;
    for path in shortcuts {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let name = stem.to_lowercase();
        if ["uninstall", "readme", "help", "license", "website"].iter().any(|w| name.contains(w)) {
            continue;
        }
        let rank = if name == want {
            0
        } else if name.starts_with(want) {
            1
        } else if name.split(|c: char| !c.is_alphanumeric()).any(|word| word == want) {
            2
        } else {
            continue;
        };
        if best.is_none_or(|(r, len, _)| (rank, name.len()) < (r, len)) {
            best = Some((rank, name.len(), path));
        }
    }
    best.map(|(_, _, p)| p.clone())
}

/// The lowercase file stem of an executable path or name (`C:\x\Notepad.exe`
/// and `notepad.exe` are both `notepad`).
fn exe_stem(path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path).to_lowercase();
    file.strip_suffix(".exe").unwrap_or(&file).to_string()
}

/// The topmost real window of a running app whose executable is one of
/// `stems`. Matched on the program file, never on a window title (a web page
/// can call itself anything). Explorer always has windows (the taskbar), so a
/// folder always opens a new one.
fn running_window(stems: &[String]) -> Option<HWND> {
    let me = std::process::id();
    probe::raw_windows()
        .into_iter()
        .filter(|w| w.visible && !w.cloaked && !w.tool && w.bounds[2] > w.bounds[0] && w.bounds[3] > w.bounds[1])
        .find(|w| {
            let (pid, _) = winlist::owner(w);
            pid != me
                && probe::image_path(pid).is_some_and(|p| {
                    let stem = exe_stem(&p);
                    stem != "explorer" && stems.contains(&stem)
                })
        })
        .map(|w| probe::hwnd(w.hwnd))
}

/// Bring a window to the front and give it the keyboard. Windows refuses a
/// plain SetForegroundWindow from an app that is not in front itself, so the
/// second try joins the front window's input queue for the call.
fn bring_to_front(h: HWND) -> bool {
    // SAFETY: window calls on a handle that was just enumerated; a stale
    // handle fails harmlessly.
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
        if GetForegroundWindow() == h {
            return true;
        }
        let front = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        let joined = front != 0 && front != me && AttachThreadInput(me, front, true).as_bool();
        let _ = BringWindowToTop(h);
        let _ = SetForegroundWindow(h);
        if joined {
            let _ = AttachThreadInput(me, front, false);
        }
        GetForegroundWindow() == h
    }
}

/// After a launch: wait (up to 3 s) for the app's window and make sure it is
/// in front, so the keys of the next line go to it and nowhere else.
fn settle(stems: &[String], before: HWND) {
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        if let Some(h) = running_window(stems) {
            bring_to_front(h);
            return;
        }
        // A Store app runs under another program name: a new window in front
        // that is not this app is what was opened.
        // SAFETY: plain queries.
        let front = unsafe { GetForegroundWindow() };
        if front != before && !front.is_invalid() && probe::pid_of(front) != std::process::id() {
            return;
        }
    }
}

/// File types `open "name.ext"` may open: pictures, documents, media and 3D
/// files. Programs, scripts, shortcuts and installers are never opened by name.
const DOCUMENT_TYPES: [&str; 27] = [
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "svg", "pdf", "txt", "md", "csv", "rtf", "docx", "xlsx",
    "pptx", "mp3", "wav", "mp4", "mov", "mkv", "blend", "obj", "stl", "fbx", "glb",
];

/// A document with exactly this file name in Downloads, Desktop, Documents
/// or Pictures (not their subfolders).
fn find_document(name: &str) -> Option<PathBuf> {
    let ext = name.rsplit_once('.')?.1.to_lowercase();
    if !DOCUMENT_TYPES.contains(&ext.as_str()) {
        return None;
    }
    let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
    ["Downloads", "Desktop", "Documents", "Pictures"].iter().find_map(|folder| {
        let entries = std::fs::read_dir(home.join(folder)).ok()?;
        entries
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_file() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(name)))
    })
}

/// Open `name`. Returns what the brain reads back (`via`, `opened_app`).
pub fn open(name: &str) -> Result<Value, String> {
    let name = name.trim();
    if is_link(name) {
        shell_open(name)?;
        return Ok(json!({ "via": "open", "opened": "link" }));
    }
    if !is_plain_name(name) {
        return Err("bad_command: open takes an app or folder name or a web link, not a path or a command".into());
    }
    let want = name.to_lowercase();
    let want = want.trim_end_matches(".exe").trim();
    if let Some((_, target)) = FOLDERS.iter().find(|(n, _)| *n == want) {
        shell_open(target)?;
        return Ok(json!({ "via": "open", "opened": "folder", "opened_app": "File Explorer" }));
    }
    // A document by its file name ("001.jpg"), looked up in the user's own
    // folders. The path is built here, never taken from the model, and only
    // documents open this way: nothing that runs.
    if let Some(file) = find_document(name) {
        if let Some(path) = file.to_str() {
            shell_open(path)?;
            return Ok(json!({ "via": "open", "opened": "document" }));
        }
    }
    let alias = ALIASES.iter().find(|(n, _)| *n == want).map(|(_, target)| *target);
    // The program names this app may run under: its own name and its alias.
    let mut stems = vec![exe_stem(want)];
    if let Some(target) = alias.filter(|t| t.ends_with(".exe")) {
        stems.push(exe_stem(target));
    }
    // Already running: switch to it, as `open` does on a Mac. A second
    // `open "Notepad"` never starts a second Notepad.
    if let Some(h) = running_window(&stems) {
        if bring_to_front(h) {
            return Ok(json!({ "via": "open", "opened": "switched", "opened_app": name }));
        }
        return Err(format!("open_failed: \"{name}\" is running but Windows did not let it come to the front"));
    }
    // SAFETY: a plain query.
    let before = unsafe { GetForegroundWindow() };
    let mut shortcuts = Vec::new();
    for root in start_menu_roots() {
        collect_shortcuts(&root, 0, &mut shortcuts);
    }
    if let Some(link) = pick_shortcut(want, &shortcuts)
        && let Some(path) = link.to_str()
        && shell_open(path).is_ok()
    {
        let shown = link.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
        settle(&stems, before);
        return Ok(json!({ "via": "open", "opened": "shortcut", "opened_app": shown }));
    }
    if let Some(target) = alias
        && shell_open(target).is_ok()
    {
        settle(&stems, before);
        return Ok(json!({ "via": "open", "opened": "alias", "opened_app": name }));
    }
    // The bare name: the shell looks in App Paths and PATH (notepad, mspaint).
    if !want.contains(' ') && shell_open(want).is_ok() {
        settle(&stems, before);
        return Ok(json!({ "via": "open", "opened": "name", "opened_app": name }));
    }
    // Nothing was opened or pressed: the planner is told, and tries another way.
    Err(format!("open_not_found: no app, folder or document named \"{name}\" was found on this PC"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_plain_names_are_told_apart() {
        assert!(is_link("https://example.com/a%20b"));
        assert!(is_link("mailto:user@example.com"));
        assert!(!is_link("https://example.com/a b"));
        assert!(!is_link("file:///C:/Windows/System32/cmd.exe"));
        assert!(is_plain_name("Notepad"));
        assert!(is_plain_name("Visual Studio Code"));
        for bad in [r"C:\Windows\System32\cmd.exe", "cmd /c del x", r"..\x", "a|b", "notepad;calc", "", "x:y"] {
            assert!(!is_plain_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_program_is_named_by_its_file_stem() {
        assert_eq!(exe_stem(r"C:\Program Files\WindowsApps\Microsoft.WindowsNotepad_11\Notepad\Notepad.exe"), "notepad");
        assert_eq!(exe_stem("msedge.exe"), "msedge");
        assert_eq!(exe_stem("notepad"), "notepad");
    }

    #[test]
    fn the_closest_shortcut_wins_and_uninstallers_never_do() {
        let s: Vec<PathBuf> = ["Notepad++.lnk", "Uninstall Notepad.lnk", "Notepad.lnk", "Visual Studio Code.lnk", "Code Help.lnk"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(pick_shortcut("notepad", &s), Some(PathBuf::from("Notepad.lnk")));
        assert_eq!(pick_shortcut("code", &s), Some(PathBuf::from("Visual Studio Code.lnk")));
        assert_eq!(pick_shortcut("visual studio", &s), Some(PathBuf::from("Visual Studio Code.lnk")));
        assert_eq!(pick_shortcut("excel", &s), None);
    }
}
