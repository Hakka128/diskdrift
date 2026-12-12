//! Which language the app speaks: Simplified Chinese or English.
//!
//! The page has its own wording (`ui/i18n.js`); this is for what the backend
//! says itself: error messages, the tray menu, dialogs, and the notes of the
//! scheduled run. The choice is a setting ("system", Chinese or English); the
//! process keeps the language it resolves to here, set at start-up and
//! whenever the setting changes.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::settings::Language;

static ENGLISH: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Chinese,
    English,
}

impl Lang {
    /// What the page is told: `zh` or `en`.
    pub fn code(self) -> &'static str {
        match self {
            Lang::Chinese => "zh",
            Lang::English => "en",
        }
    }
}

pub fn set(lang: Lang) {
    ENGLISH.store(lang == Lang::English, Ordering::Relaxed);
}

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// The language a setting means here.
pub fn resolve(choice: Language) -> Lang {
    match choice {
        Language::System => system(),
        Language::Chinese => Lang::Chinese,
        Language::English => Lang::English,
    }
}

/// The system's display language: Chinese if it is any Chinese, else English.
pub fn system() -> Lang {
    if system_is_chinese() {
        Lang::Chinese
    } else {
        Lang::English
    }
}

#[cfg(windows)]
fn system_is_chinese() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: takes nothing, returns a LANGID; always safe to call.
    let language = unsafe { GetUserDefaultUILanguage() };
    // The primary language is the low ten bits; LANG_CHINESE is 0x04.
    language & 0x3ff == 0x04
}

#[cfg(not(windows))]
fn system_is_chinese() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|value| value.starts_with("zh"))
}

/// The wording for the language on: `tr!(chinese, english)`. Both arms are
/// expressions of the same type; only the one used is evaluated.
macro_rules! tr {
    ($chinese:expr, $english:expr $(,)?) => {
        if $crate::lang::english() {
            $english
        } else {
            $chinese
        }
    };
}
pub(crate) use tr;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_resolves_to_a_language() {
        assert_eq!(resolve(Language::Chinese), Lang::Chinese);
        assert_eq!(resolve(Language::English), Lang::English);
        assert_eq!(resolve(Language::System), system());
        assert_eq!(Lang::Chinese.code(), "zh");
        assert_eq!(Lang::English.code(), "en");
    }
}
