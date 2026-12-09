//! Shared Leptos (CSR) Rust-WASM UI entrypoints for OpenOutlookRust.
//!
//! All migrated windows and views compile into a single `.wasm` bundle so the
//! Leptos runtime overhead is paid only once across the entire application.

mod calendar;
mod compose;
mod compose_dom;
mod mail_shell;
mod main_dialogs;
mod people;
mod reader;
mod reminders;
mod tauri;

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn mount_reminders() {
    reminders::mount_reminders();
}

#[wasm_bindgen]
pub fn mount_reader() {
    reader::mount_reader();
}

#[wasm_bindgen]
pub fn mount_people() {
    people::mount_people();
}

#[wasm_bindgen]
pub fn mount_calendar() {
    calendar::mount_calendar();
}

#[wasm_bindgen]
pub fn mount_compose() {
    compose::mount_compose();
}

#[wasm_bindgen]
pub fn mount_main_dialogs() {
    main_dialogs::mount_main_dialogs();
}

#[wasm_bindgen]
pub fn mount_mail_shell() {
    mail_shell::mount_mail_shell();
}
