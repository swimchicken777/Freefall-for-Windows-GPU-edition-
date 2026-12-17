//! Interface language: English (the source text) or Traditional Chinese.
//!
//! Every piece of text the app paints goes through `Canvas::draw_text*` and
//! `measure_text`, so the translation happens there, in one place: a painted
//! string that has an entry in `zh_tw::TABLE` is replaced, anything else (a
//! task title, a model name, text the user typed) is painted as it is.
//! Menus and other text that Windows draws call `tr` themselves.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

mod zh_tw;

const EN: u8 = 0;
const ZH_TW: u8 = 1;
static LANG: AtomicU8 = AtomicU8::new(EN);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

/// The setting values, in the order the Settings row cycles through them.
pub const CHOICES: [&str; 3] = ["auto", "en", "zh-TW"];

/// What the Settings row shows for a setting value.
pub fn choice_label(code: &str) -> &'static str {
    match code {
        "en" => "English",
        "zh-TW" => "繁體中文",
        _ => "Auto (follow Windows)",
    }
}

/// The next setting value after `code`.
pub fn next_choice(code: &str) -> &'static str {
    let i = CHOICES.iter().position(|c| *c == code).unwrap_or(0);
    CHOICES[(i + 1) % CHOICES.len()]
}

/// Apply a setting value: "en", "zh-TW", or anything else for "follow the
/// Windows display language" (Chinese when that is any Chinese locale).
pub fn set(code: &str) {
    // FREEFALL_UI_LANG=en|zh-TW overrides the setting (for screenshots and tests).
    let forced = std::env::var("FREEFALL_UI_LANG").ok();
    let code = forced.as_deref().unwrap_or(code);
    let lang = match code {
        "en" => EN,
        "zh-TW" => ZH_TW,
        _ => {
            // The low ten bits of a language id are the primary language; 0x04 is Chinese.
            let primary = unsafe { GetUserDefaultUILanguage() } & 0x3ff;
            if primary == 0x04 { ZH_TW } else { EN }
        }
    };
    LANG.store(lang, Ordering::Relaxed);
}

/// The locale name DirectWrite lays text out with. In Chinese it picks the
/// Traditional Chinese forms of the characters that fonts draw differently
/// per region.
pub fn locale() -> windows::core::PCWSTR {
    if is_chinese() { windows::core::w!("zh-TW") } else { windows::core::w!("en-us") }
}

pub fn is_chinese() -> bool {
    LANG.load(Ordering::Relaxed) == ZH_TW
}

fn table() -> &'static HashMap<&'static str, &'static str> {
    static T: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    T.get_or_init(|| zh_tw::TABLE.iter().copied().collect())
}

/// `text` in the interface language. Text without an entry comes back as it is.
pub fn tr(text: &str) -> Cow<'_, str> {
    if !is_chinese() || text.is_empty() {
        return Cow::Borrowed(text);
    }
    if let Some(t) = table().get(text) {
        return Cow::Borrowed(t);
    }
    // Text built from a fixed part and a value ("Install Fast (8B) · 6 GB"):
    // the fixed part at the start or the end is translated, the value kept.
    for (en, zh) in zh_tw::PREFIXES {
        if let Some(rest) = text.strip_prefix(en) {
            return Cow::Owned(format!("{zh}{}", tr(rest)));
        }
    }
    for (en, zh) in zh_tw::SUFFIXES {
        if let Some(rest) = text.strip_suffix(en) {
            return Cow::Owned(format!("{rest}{zh}"));
        }
    }
    note_missing(text);
    Cow::Borrowed(text)
}

/// With FREEFALL_UI_DUMP_TEXT=<file>, every painted string that has no
/// translation is written to that file once: how the table is kept complete.
fn note_missing(text: &str) {
    use std::collections::HashSet;
    use std::io::Write;
    use std::sync::Mutex;
    static PATH: OnceLock<Option<std::ffi::OsString>> = OnceLock::new();
    static SEEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    let Some(path) = PATH.get_or_init(|| std::env::var_os("FREEFALL_UI_DUMP_TEXT")) else {
        return;
    };
    let Ok(mut seen) = SEEN.lock() else {
        return;
    };
    if seen.get_or_insert_with(HashSet::new).insert(text.to_string()) {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{}", text.replace('\n', "\\n"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_is_left_alone_and_chinese_is_looked_up() {
        LANG.store(EN, Ordering::Relaxed);
        assert_eq!(tr("Settings"), "Settings");
        LANG.store(ZH_TW, Ordering::Relaxed);
        assert_eq!(tr("Settings"), "設定");
        assert_eq!(tr("a task title nobody translated"), "a task title nobody translated");
        LANG.store(EN, Ordering::Relaxed);
    }

    #[test]
    fn no_entry_is_listed_twice_or_left_empty() {
        let mut seen = std::collections::HashSet::new();
        for (en, zh) in zh_tw::TABLE {
            assert!(seen.insert(*en), "listed twice: {en}");
            assert!(!zh.trim().is_empty(), "empty translation for: {en}");
        }
    }

    #[test]
    fn the_setting_cycles_through_every_choice() {
        assert_eq!(next_choice("auto"), "en");
        assert_eq!(next_choice("en"), "zh-TW");
        assert_eq!(next_choice("zh-TW"), "auto");
        assert_eq!(next_choice("something else"), "en");
    }
}
