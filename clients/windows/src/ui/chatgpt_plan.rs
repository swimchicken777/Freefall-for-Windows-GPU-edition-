//! "Use my ChatGPT plan": is the user's Codex CLI here and signed in?
//!
//! As `app/Sources/FreefallApp/ChatGPTPlanOption.swift`: runs only
//! `codex login status` and keeps a category. Its output is dropped, and
//! Codex's own credential files are never opened.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

/// The model spec that plans through the Codex CLI with Codex's own default model.
pub const SPEC: &str = "chatgpt:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexSignIn {
    /// Not looked yet (the check runs off the UI thread).
    Unknown,
    NotInstalled,
    NotSignedIn,
    /// Signed in with an API key: that is not a ChatGPT plan.
    ApiKey,
    SignedIn,
}

static STATE: Mutex<CodexSignIn> = Mutex::new(CodexSignIn::Unknown);

pub fn state() -> CodexSignIn {
    STATE.lock().map(|s| *s).unwrap_or(CodexSignIn::Unknown)
}

/// Look again, off the calling thread; `done` runs there when the answer is in.
pub fn refresh(done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let found = probe();
        if let Ok(mut s) = STATE.lock() {
            *s = found;
        }
        done();
    });
}

/// Where the Codex installer puts it; else whatever `codex` PATH finds.
fn codex_exe() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(local).join("Programs").join("OpenAI").join("Codex").join("bin").join("codex.exe");
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("codex.exe")
}

fn probe() -> CodexSignIn {
    // CREATE_NO_WINDOW: no console window flashes up from the windowless app.
    let out = Command::new(codex_exe()).args(["login", "status"]).creation_flags(0x0800_0000).output();
    let Ok(out) = out else {
        return CodexSignIn::NotInstalled;
    };
    classify(out.status.success(), &format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// The same reading as the brain's `chatgpt.login_status`.
fn classify(ok: bool, text: &str) -> CodexSignIn {
    let t = text.to_ascii_lowercase();
    if !ok || t.contains("not logged in") {
        CodexSignIn::NotSignedIn
    } else if t.contains("chatgpt") {
        CodexSignIn::SignedIn
    } else if t.contains("api key") {
        CodexSignIn::ApiKey
    } else {
        CodexSignIn::NotSignedIn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_status_words_become_a_category() {
        assert_eq!(classify(true, "Logged in using ChatGPT"), CodexSignIn::SignedIn);
        assert_eq!(classify(true, "Logged in using an API key - sk-***"), CodexSignIn::ApiKey);
        assert_eq!(classify(true, "Not logged in"), CodexSignIn::NotSignedIn);
        assert_eq!(classify(false, "ChatGPT"), CodexSignIn::NotSignedIn);
        assert_eq!(classify(true, ""), CodexSignIn::NotSignedIn);
    }
}
