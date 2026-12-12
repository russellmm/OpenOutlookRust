//! Native Windows 10/11 Spell Checking backend via `Win32::Globalization::ISpellChecker`.

#![cfg(target_os = "windows")]

use std::ffi::c_void;

use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_OK};
use windows::Win32::Globalization::{
    CORRECTIVE_ACTION_NONE, GetUserDefaultLocaleName, ISpellChecker, ISpellCheckerFactory,
    ISpellingError, SpellCheckerFactory,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::core::{HSTRING, PWSTR};

use crate::SpellBackend;

pub struct WindowsSpellSession {
    checker: ISpellChecker,
    language: String,
}

fn user_locale_candidates() -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = [0u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(&mut buf) };
    if len > 1 {
        let s = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
        if !s.trim().is_empty() {
            out.push(s);
        }
    }
    if !out.iter().any(|l| l.eq_ignore_ascii_case("en-US")) {
        out.push("en-US".to_string());
    }
    if !out.iter().any(|l| l.eq_ignore_ascii_case("en")) {
        out.push("en".to_string());
    }
    out
}

impl WindowsSpellSession {
    /// Initializes COM on the current worker thread and opens the OS `ISpellChecker`.
    pub fn open() -> Option<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return None;
        }
        let factory: ISpellCheckerFactory =
            unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER) }.ok()?;

        for lang in user_locale_candidates() {
            let h_lang = HSTRING::from(lang.as_str());
            let supported = unsafe { factory.IsSupported(&h_lang) }
                .map(|b| b.as_bool())
                .unwrap_or(false);
            if supported {
                if let Ok(checker) = unsafe { factory.CreateSpellChecker(&h_lang) } {
                    return Some(Self {
                        checker,
                        language: lang,
                    });
                }
            }
        }
        None
    }
}

impl SpellBackend for WindowsSpellSession {
    fn language(&self) -> &str {
        &self.language
    }

    fn is_available(&self) -> bool {
        true
    }

    fn is_correct(&self, word: &str) -> bool {
        let h_word = HSTRING::from(word);
        let Ok(errors) = (unsafe { self.checker.Check(&h_word) }) else {
            return true;
        };
        loop {
            let mut next_err: Option<ISpellingError> = None;
            let hr = unsafe { errors.Next(&mut next_err) };
            if hr != S_OK {
                break;
            }
            if let Some(err) = next_err {
                let action = unsafe { err.CorrectiveAction() }.unwrap_or(CORRECTIVE_ACTION_NONE);
                if action != CORRECTIVE_ACTION_NONE {
                    return false;
                }
            }
        }
        true
    }

    fn suggest(&self, word: &str, max: usize) -> Vec<String> {
        if max == 0 {
            return Vec::new();
        }
        let h_word = HSTRING::from(word);
        let Ok(enum_str) = (unsafe { self.checker.Suggest(&h_word) }) else {
            return Vec::new();
        };
        let mut results = Vec::new();
        let mut buf = [PWSTR::null(); 8];
        let mut fetched = 0u32;
        let _ = unsafe { enum_str.Next(&mut buf, Some(&mut fetched)) };
        let count = (fetched as usize).min(buf.len());
        for pwstr in buf.iter().take(count) {
            if !pwstr.is_null() {
                if results.len() < max {
                    if let Ok(s) = unsafe { pwstr.to_string() } {
                        let trimmed = s.trim();
                        if !trimmed.is_empty() && !results.iter().any(|r| r == trimmed) {
                            results.push(trimmed.to_string());
                        }
                    }
                }
                unsafe { CoTaskMemFree(Some(pwstr.0 as *const c_void)) };
            }
        }
        results
    }
}
