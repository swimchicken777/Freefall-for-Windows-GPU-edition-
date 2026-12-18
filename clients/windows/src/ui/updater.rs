//! Signed GitHub release update checker (`freefall update --check --json`).
//!
//! 1:1 port of `app/Sources/FreefallApp/UpdateController.swift`.

use std::path::Path;
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// This edition's own release number (the crate version is the protocol's).
/// The installer build sets it from its `-Version`; the number here is for
/// a build made by hand, and names the release it leads to.
pub const EDITION_VERSION: &str = match option_env!("FREEFALL_EDITION_VERSION") {
    Some(v) => v,
    None => "0.1.9-dev",
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateStatus {
    pub current: String,
    pub latest: Option<String>,
    pub update_available: bool,
    pub release_url: String,
    pub note: String,
}

impl Default for UpdateStatus {
    fn default() -> Self {
        Self {
            current: EDITION_VERSION.to_string(),
            latest: None,
            update_available: false,
            release_url: "https://github.com/swimchicken777/Freefall-for-Windows-GPU-edition-/releases".into(),
            note: "New builds of this edition are listed on its Releases page.".into(),
        }
    }
}

/// This edition has no update feed of its own yet: `freefall update --check`
/// looks at another project's releases, so it is not asked. The Releases
/// button opens this edition's page.
pub fn check_for_updates(_python_exe: Option<&Path>) -> UpdateStatus {
    let mut st = UpdateStatus::default();
    st.note = "This edition does not check by itself yet. Open Releases to see whether a newer build is out.".into();
    st
}

#[allow(dead_code)]
fn check_upstream_updates(python_exe: Option<&Path>) -> UpdateStatus {
    let mut st = UpdateStatus::default();
    let Some(py) = python_exe else {
        st.note = "Open GitHub Releases to check for newer Windows MSI builds.".into();
        return st;
    };
    let mut cmd = Command::new(py);
    cmd.args(["-m", "freefall.cli", "update", "--check", "--json"]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output();
    match out {
        Ok(o) if o.status.success() => {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&o.stdout) {
                st.latest = v["latest"].as_str().map(str::to_string);
                st.update_available = v["update_available"].as_bool().unwrap_or(false);
                if let Some(url) = v["url"].as_str() {
                    st.release_url = url.to_string();
                }
                st.note = if st.update_available {
                    format!("Freefall {} is available.", st.latest.as_deref().unwrap_or("new"))
                } else {
                    format!("You're up to date (v{}).", st.current)
                };
            }
        }
        _ => {
            st.note = "Could not check GitHub releases right now.".into();
        }
    }
    st
}
