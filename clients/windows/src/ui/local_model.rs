//! One-click local model: an open vision model that runs on this PC's GPU
//! through Ollama, so no screen ever leaves the machine.
//!
//! The button in Settings calls [`install`] on a worker thread. It installs
//! Ollama when it is missing (winget), downloads the model, and registers it
//! under the name the brain is then pointed at.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The two local set-ups. Both use open Qwen3-VL models through Ollama.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// The 8B model plans: the quickest answers.
    Fast,
    /// The 32B model plans: better at long tasks, slower per step.
    Accurate,
}

impl Tier {
    pub const ALL: [Tier; 2] = [Tier::Fast, Tier::Accurate];

    /// The open model that is downloaded.
    pub fn base(self) -> &'static str {
        match self {
            Tier::Fast => "qwen3-vl:8b-instruct",
            Tier::Accurate => "qwen3-vl:32b-instruct",
        }
    }

    /// The name it is registered under, with a context window large enough
    /// for a screenshot plus the element list.
    pub fn name(self) -> &'static str {
        match self {
            Tier::Fast => "freefall-planner",
            Tier::Accurate => "freefall-planner-large",
        }
    }

    /// What the planner is set to once it is installed.
    pub fn provider(self) -> String {
        format!("ollama:{}", self.name())
    }

    /// What decides alongside it: Freefall's own offline rules ("local"),
    /// which answer at once. A small local model was tried in this role and
    /// answered "the screen changed, plan again" on every turn, so a task
    /// never got past its first step.
    pub fn decider(self) -> String {
        LOCAL_DECIDER.to_string()
    }

    pub fn label(self) -> &'static str {
        match self {
            Tier::Fast => "Fast (8B)",
            Tier::Accurate => "Accurate (32B)",
        }
    }

    pub fn size(self) -> &'static str {
        match self {
            Tier::Fast => "6 GB",
            Tier::Accurate => "20 GB",
        }
    }
}

/// The offline rule-based decision maker that ships with the brain.
pub const LOCAL_DECIDER: &str = "local";

/// A short description for the card.
pub const BLURB: &str = "Experimental: open Qwen3-VL models on this PC's GPU. Nothing leaves this PC, but tasks may not finish.";

const NO_WINDOW: u32 = 0x0800_0000;

/// The decision model that goes with a planner: a cloud planner uses the
/// upstream default when its key is there; everything else (a local planner,
/// or no key) uses the brain's offline rules, the fallback upstream names.
pub fn decider_for(provider_spec: &str, has_openai_key: bool) -> String {
    let vendor = provider_spec.split(':').next().unwrap_or("");
    if matches!(vendor, "ollama" | "lmstudio" | "fake") || !has_openai_key {
        LOCAL_DECIDER.to_string()
    } else {
        "openai:gpt-6-luna".to_string()
    }
}

pub fn ollama_exe() -> Option<PathBuf> {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let p = dir.join("ollama.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let p = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join("Ollama").join("ollama.exe");
    p.is_file().then_some(p)
}

/// Which of the two set-ups are already on this PC, asked from Ollama itself
/// (its list is the only place that names models registered locally).
pub fn installed_tiers() -> [bool; 2] {
    let Some(exe) = ollama_exe() else {
        return [false, false];
    };
    let listed: Vec<String> = Command::new(exe)
        .arg("list")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW)
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.split_whitespace().next().map(|n| n.trim_end_matches(":latest").to_string()))
                .collect()
        })
        .unwrap_or_default();
    let has = |t: Tier| listed.iter().any(|n| n == t.name());
    [has(Tier::Fast), has(Tier::Accurate)]
}

/// The last "NN%" in a piece of progress output.
fn percent(text: &str) -> Option<String> {
    let end = text.rfind('%')?;
    let digits: String = text[..end].chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    Some(format!("{}%", digits.chars().rev().collect::<String>()))
}

/// Run one Ollama command without a console window, reporting download
/// progress. Ollama draws its progress with terminal control codes; those are
/// cut out and only the percentage is passed on.
fn run(exe: &Path, args: &[&str], progress: &dyn Fn(String)) -> Result<(), String> {
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .creation_flags(NO_WINDOW)
        .spawn()
        .map_err(|e| format!("could not start Ollama: {e}"))?;
    let mut err = child.stderr.take().ok_or("no output from Ollama")?;
    let (mut buf, mut piece, mut in_code) = ([0u8; 4096], Vec::<u8>::new(), false);
    let (mut last_pct, mut last_text) = (String::new(), String::new());
    let mut flush = |piece: &mut Vec<u8>| {
        let text = String::from_utf8_lossy(piece).trim().to_string();
        piece.clear();
        if text.is_empty() {
            return;
        }
        match percent(&text) {
            Some(p) if p != last_pct => {
                progress(format!("Downloading the model: {p}"));
                last_pct = p;
            }
            Some(_) => {}
            None => last_text = text,
        }
    };
    loop {
        let n = err.read(&mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            if in_code {
                // A control code ends at its first letter.
                if b.is_ascii_alphabetic() {
                    in_code = false;
                }
            } else if b == 0x1B {
                flush(&mut piece);
                in_code = true;
            } else if b == b'\r' || b == b'\n' {
                flush(&mut piece);
            } else {
                piece.push(b);
            }
        }
    }
    flush(&mut piece);
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else if last_text.is_empty() {
        Err(format!("ollama {} failed", args.join(" ")))
    } else {
        Err(last_text)
    }
}

/// Install everything a local set-up needs. Blocking: call it off the UI
/// thread. `progress` gets short lines to show next to the button.
pub fn install(tier: Tier, progress: &dyn Fn(String)) -> Result<(), String> {
    let exe = match ollama_exe() {
        Some(e) => e,
        None => {
            progress("Installing Ollama…".into());
            let _ = Command::new("winget")
                .args(["install", "-e", "--id", "Ollama.Ollama", "--silent", "--accept-package-agreements", "--accept-source-agreements"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(NO_WINDOW)
                .status();
            ollama_exe().ok_or(
                "Ollama could not be installed automatically. Get it from ollama.com/download, then press the button again.",
            )?
        }
    };
    let have = installed_names(&exe);
    for t in [tier] {
        if have.iter().any(|n| n == t.name()) {
            continue;
        }
        let what = t.label();
        progress(format!("Downloading {what}…"));
        let tell = |m: String| progress(m.replace("the model", what));
        let pull = ["pull", t.base()];
        if let Err(first) = run(&exe, &pull, &tell) {
            // Most often Ollama is installed but not running: start it and try once more.
            let _ = Command::new(&exe)
                .arg("serve")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(NO_WINDOW)
                .spawn();
            std::thread::sleep(std::time::Duration::from_secs(4));
            run(&exe, &pull, &tell).map_err(|e| format!("{e} (first try: {first})"))?;
        }
        progress(format!("Preparing {what}…"));
        let dir = std::env::temp_dir().join("freefall-local-model");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let modelfile = dir.join(format!("Modelfile-{}", t.name()));
        std::fs::write(&modelfile, format!("FROM {}\nPARAMETER num_ctx 8192\n", t.base())).map_err(|e| e.to_string())?;
        let path = modelfile.to_string_lossy().to_string();
        run(&exe, &["create", t.name(), "-f", &path], &tell)?;
    }
    Ok(())
}

fn installed_names(exe: &Path) -> Vec<String> {
    Command::new(exe)
        .arg("list")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW)
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.split_whitespace().next().map(|n| n.trim_end_matches(":latest").to_string()))
                .collect()
        })
        .unwrap_or_default()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_last_percentage() {
        assert_eq!(percent("pulling a0c1f7c1356e:  42% ▕███   ▏ 2.6 GB/6.2 GB").as_deref(), Some("42%"));
        assert_eq!(percent("pulling manifest"), None);
        assert_eq!(percent("10% then 100%").as_deref(), Some("100%"));
    }

    #[test]
    fn a_local_planner_decides_locally() {
        assert_eq!(decider_for("ollama:freefall-planner", true), "local");
        assert_eq!(decider_for("ollama:freefall-planner-large", true), "local");
        assert_eq!(decider_for("openrouter:anthropic/claude-haiku-5.5", true), "openai:gpt-6-luna");
        assert_eq!(decider_for("openrouter:anthropic/claude-haiku-5.5", false), "local");
    }

    /// Runs the real install against this PC's Ollama (downloads if missing).
    #[test]
    #[ignore]
    fn installs_for_real() {
        let r = install(Tier::Accurate, &|m| eprintln!("progress: {m}"));
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(installed_tiers(), [true, true]);
    }
}
