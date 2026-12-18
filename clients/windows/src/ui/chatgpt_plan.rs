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

/// One model the signed-in plan offers, as the Codex CLI lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanModel {
    pub id: String,
    pub name: String,
    /// The one Codex uses when no model is named (`chatgpt:`).
    pub default: bool,
}

static MODELS: Mutex<Vec<PlanModel>> = Mutex::new(Vec::new());

/// The plan's models, empty until `refresh_models` has an answer.
pub fn models() -> Vec<PlanModel> {
    MODELS.lock().map(|m| m.clone()).unwrap_or_default()
}

/// Ask the brain (`freefall models --provider chatgpt --json`), which asks the
/// user's own Codex CLI on its locked-down command line. Off the calling
/// thread; `done` runs there when the list changed. A failure keeps the old list.
pub fn refresh_models(python: std::path::PathBuf, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let out = Command::new(python)
            .args(["-m", "freefall.cli", "models", "--provider", "chatgpt", "--json"])
            .creation_flags(0x0800_0000)
            .output();
        let Ok(out) = out else { return };
        if !out.status.success() {
            return;
        }
        let found = parse_models(&String::from_utf8_lossy(&out.stdout));
        if found.is_empty() {
            return;
        }
        if let Ok(mut m) = MODELS.lock() {
            *m = found;
        }
        done();
    });
}

fn parse_models(json: &str) -> Vec<PlanModel> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    v["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["id"].as_str()?.trim();
            // A model id goes into the spec as it is: nothing odd in it.
            if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c)) {
                return None;
            }
            Some(PlanModel { id: id.into(), name: m["name"].as_str().unwrap_or(id).into(), default: m["default"].as_bool() == Some(true) })
        })
        .collect()
}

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

    #[test]
    fn the_model_list_keeps_plain_ids_only() {
        let got = parse_models(r#"{"vendor":"chatgpt","models":[{"id":"gpt-a","name":"GPT A","default":true},{"id":"bad id"},{"name":"x"},{"id":"gpt-b"}]}"#);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].id.as_str(), got[0].name.as_str(), got[0].default), ("gpt-a", "GPT A", true));
        assert_eq!((got[1].id.as_str(), got[1].name.as_str(), got[1].default), ("gpt-b", "gpt-b", false));
        assert!(parse_models("not json").is_empty());
    }
}
