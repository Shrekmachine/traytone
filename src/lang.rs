//! German and English texts. Both stand side by side in the code, so none can be forgotten.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use windows::Win32::Globalization::GetUserDefaultUILanguage;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// German if Windows is in German, otherwise English.
    Auto,
    De,
    En,
}

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set(language: Language) {
    let english = match language {
        Language::Auto => !is_german(unsafe { GetUserDefaultUILanguage() }),
        Language::De => false,
        Language::En => true,
    };
    ENGLISH.store(english, Ordering::Relaxed);
}

/// The lower 10 bits of a language ID are the language, the upper ones the country.
fn is_german(id: u16) -> bool {
    id & 0x3FF == 0x07
}

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub fn t(german: &'static str, english_text: &'static str) -> &'static str {
    if english() { english_text } else { german }
}

/// For constants: a German and an English text.
pub type Pair = [&'static str; 2];

pub fn pick([german, english]: Pair) -> &'static str {
    t(german, english)
}

/// Like `format!`, with a German and an English format string.
macro_rules! tr {
    ($german:literal, $english:literal $(, $($arg:tt)*)?) => {
        if $crate::lang::english() {
            format!($english $(, $($arg)*)?)
        } else {
            format!($german $(, $($arg)*)?)
        }
    };
}
pub(crate) use tr;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn german_is_recognised_in_every_country() {
        for id in [0x0407, 0x0807, 0x0C07, 0x1007] {
            assert!(is_german(id), "{id:04X}");
        }
        for id in [0x0409, 0x0809, 0x040C, 0x0413, 0] {
            assert!(!is_german(id), "{id:04X}");
        }
    }
}
