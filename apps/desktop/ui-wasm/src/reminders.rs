//! Leptos (CSR) Rust-WASM UI for the OpenOutlookRust Reminders popout window.

use std::collections::BTreeSet;
use std::time::Duration;

use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};

use crate::tauri;

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct ReminderViewItem {
    #[serde(default)]
    account_id: String,
    #[serde(default)]
    account_email: String,
    #[serde(default)]
    event_id: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    location: String,
    #[serde(default)]
    event_start_iso: String,
    #[serde(default)]
    event_start_unix: i64,
    #[serde(default)]
    key: String,
    #[serde(default)]
    due_in_text: String,
    #[serde(default)]
    is_overdue: bool,
    #[serde(default)]
    date_range_text: String,
}

#[derive(Debug, Clone, Serialize)]
struct ReminderTarget {
    account_id: String,
    event_id: String,
    event_start_unix: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FocusCalendarArgs {
    date_iso: String,
}

#[derive(Debug, Serialize)]
struct DismissArgs {
    targets: Vec<ReminderTarget>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SnoozeArgs {
    targets: Vec<ReminderTarget>,
    snooze_minutes: u32,
}

fn to_targets(list: &[ReminderViewItem]) -> Vec<ReminderTarget> {
    list.iter()
        .map(|r| ReminderTarget {
            account_id: r.account_id.clone(),
            event_id: r.event_id.clone(),
            event_start_unix: r.event_start_unix,
        })
        .collect()
}

#[component]
fn RemindersApp() -> impl IntoView {
    let (reminders, set_reminders) = signal(Vec::<ReminderViewItem>::new());
    let (selected_keys, set_selected_keys) = signal(BTreeSet::<String>::new());
    let (snooze_minutes, set_snooze_minutes) = signal(15u32);
    let (busy, set_busy) = signal(false);

    tauri::init_theme_sync();

    let reload = move || {
        spawn_local(async move {
            if let Ok(list) = tauri::invoke_no_args::<Vec<ReminderViewItem>>("get_reminders_view").await {
                let valid_keys: BTreeSet<String> = list.iter().map(|r| r.key.clone()).collect();
                let first_key = list.first().map(|r| r.key.clone());
                set_reminders.set(list);
                set_selected_keys.update(|sel| {
                    sel.retain(|k| valid_keys.contains(k));
                    if sel.is_empty() {
                        if let Some(k) = first_key {
                            sel.insert(k);
                        }
                    }
                });
            }
        });
    };

    reload();

    spawn_local(async move {
        let _ = tauri::listen_forever("reminders-updated", move |_| {
            reload();
        })
        .await;
    });

    set_interval(
        move || {
            if !reminders.get_untracked().is_empty() {
                reload();
            }
        },
        Duration::from_secs(60),
    );

    let chosen_items = Memo::new(move |_| {
        let sel = selected_keys.get();
        reminders
            .get()
            .into_iter()
            .filter(|r| sel.contains(&r.key))
            .collect::<Vec<_>>()
    });

    let primary_item = Memo::new(move |_| chosen_items.get().into_iter().next());

    Effect::new(move |_| {
        let count = reminders.get().len();
        let title = match count {
            0 => "Reminders — OpenOutlook".to_string(),
            1 => "1 Reminder — OpenOutlook".to_string(),
            n => format!("{n} Reminders — OpenOutlook"),
        };
        tauri::set_document_title(&title);
    });

    let open_item = move |date_iso: String| {
        spawn_local(async move {
            let _ = tauri::invoke_unit("focus_calendar_date", &FocusCalendarArgs { date_iso }).await;
        });
    };

    let on_open_click = move |_| {
        if let Some(primary) = primary_item.get_untracked() {
            open_item(primary.event_start_iso);
        }
    };

    let on_dismiss_click = move |_| {
        let chosen = chosen_items.get_untracked();
        if chosen.is_empty() || busy.get_untracked() {
            return;
        }
        set_busy.set(true);
        spawn_local(async move {
            let _ = tauri::invoke_unit(
                "dismiss_reminders",
                &DismissArgs {
                    targets: to_targets(&chosen),
                },
            )
            .await;
            reload();
            set_busy.set(false);
        });
    };

    let on_dismiss_all_click = move |_| {
        let all = reminders.get_untracked();
        if all.is_empty() || busy.get_untracked() {
            return;
        }
        spawn_local(async move {
            if all.len() > 1
                && !tauri::confirm_dialog(&format!("Dismiss all {} reminders?", all.len())).await
            {
                return;
            }
            set_busy.set(true);
            let _ = tauri::invoke_unit(
                "dismiss_reminders",
                &DismissArgs {
                    targets: to_targets(&all),
                },
            )
            .await;
            reload();
            set_busy.set(false);
        });
    };

    let on_snooze_click = move |_| {
        let chosen = chosen_items.get_untracked();
        if chosen.is_empty() || busy.get_untracked() {
            return;
        }
        let mins = snooze_minutes.get_untracked();
        set_busy.set(true);
        spawn_local(async move {
            let _ = tauri::invoke_unit(
                "snooze_reminders",
                &SnoozeArgs {
                    targets: to_targets(&chosen),
                    snooze_minutes: mins,
                },
            )
            .await;
            reload();
            set_busy.set(false);
        });
    };

    let on_snooze_change = move |ev: ev::Event| {
        let raw = event_target_value(&ev);
        if let Ok(mins) = raw.parse::<u32>() {
            set_snooze_minutes.set(mins);
        }
    };

    let header_subject = move || match primary_item.get() {
        Some(p) if !p.subject.is_empty() => p.subject,
        Some(_) => "(No subject)".to_string(),
        None if reminders.get().is_empty() => "No active reminders".to_string(),
        None => "Select a reminder".to_string(),
    };

    let header_when = move || match primary_item.get() {
        Some(p) => {
            let range = if !p.date_range_text.is_empty() {
                p.date_range_text
            } else {
                p.event_start_iso
            };
            format!("Start: {range}")
        }
        None => String::new(),
    };

    let header_where = move || match primary_item.get() {
        Some(p) if !p.location.is_empty() => format!("Location: {}", p.location),
        Some(p) => p.account_email,
        None => String::new(),
    };

    view! {
        <main class="rem-window">
            <header class="rem-header">
                <span class="rem-header-icon" aria-hidden="true">"🔔"</span>
                <div class="rem-header-text">
                    <div id="rem-subject" class="rem-subject">{header_subject}</div>
                    <div id="rem-when" class="rem-when">{header_when}</div>
                    <div id="rem-where" class="rem-where">{header_where}</div>
                </div>
            </header>

            <div class="rem-list-header">
                <span>"Subject"</span>
                <span style="text-align:right;">"Due in"</span>
            </div>
            <div id="rem-list" class="rem-list" tabindex="0" role="listbox" aria-label="Due reminders">
                <Show
                    when=move || !reminders.get().is_empty()
                    fallback=|| view! {
                        <div class="rem-empty">"All caught up — no due reminders."</div>
                    }
                >
                    <For
                        each=move || reminders.get()
                        key=|r| (r.key.clone(), r.due_in_text.clone(), r.is_overdue)
                        children=move |item| {
                            let row_key_sel = item.key.clone();
                            let row_key_click = item.key.clone();
                            let dbl_iso = item.event_start_iso.clone();
                            let subject_label = if item.subject.is_empty() {
                                "📅 (No subject)".to_string()
                            } else {
                                format!("📅 {}", item.subject)
                            };
                            let due_text = item.due_in_text.clone();
                            let is_overdue = item.is_overdue;

                            view! {
                                <div
                                    class="rem-row"
                                    class:selected=move || selected_keys.get().contains(&row_key_sel)
                                    on:click=move |ev: ev::MouseEvent| {
                                        let key = row_key_click.clone();
                                        let multi = ev.ctrl_key() || ev.meta_key();
                                        set_selected_keys.update(|sel| {
                                            if multi {
                                                if !sel.remove(&key) {
                                                    sel.insert(key);
                                                }
                                            } else {
                                                sel.clear();
                                                sel.insert(key);
                                            }
                                        });
                                    }
                                    on:dblclick=move |_| {
                                        open_item(dbl_iso.clone());
                                    }
                                >
                                    <span class="rem-row-subj">{subject_label}</span>
                                    <span class="rem-row-due" class:overdue=is_overdue>{due_text}</span>
                                </div>
                            }
                        }
                    />
                </Show>
            </div>

            <section class="rem-actions-row">
                <button
                    id="btn-rem-dismiss-all"
                    class="btn"
                    type="button"
                    disabled=move || busy.get() || reminders.get().is_empty()
                    on:click=on_dismiss_all_click
                >
                    "Dismiss All"
                </button>
                <div style="flex:1;"></div>
                <button
                    id="btn-rem-open"
                    class="btn"
                    type="button"
                    disabled=move || primary_item.get().is_none()
                    on:click=on_open_click
                >
                    "Open Item"
                </button>
                <button
                    id="btn-rem-dismiss"
                    class="btn btn-primary"
                    type="button"
                    disabled=move || busy.get() || chosen_items.get().is_empty()
                    on:click=on_dismiss_click
                >
                    "Dismiss"
                </button>
            </section>

            <footer class="rem-snooze-row">
                <label for="rem-snooze-select" class="rem-snooze-label">
                    "Click Snooze to be reminded again in:"
                </label>
                <div class="rem-snooze-controls">
                    <select
                        id="rem-snooze-select"
                        prop:value=move || snooze_minutes.get().to_string()
                        on:change=on_snooze_change
                    >
                        <option value="5">"5 minutes"</option>
                        <option value="10">"10 minutes"</option>
                        <option value="15" selected>"15 minutes"</option>
                        <option value="30">"30 minutes"</option>
                        <option value="60">"1 hour"</option>
                        <option value="120">"2 hours"</option>
                        <option value="240">"4 hours"</option>
                        <option value="1440">"1 day"</option>
                        <option value="10080">"1 week"</option>
                    </select>
                    <button
                        id="btn-rem-snooze"
                        class="btn"
                        type="button"
                        style="min-width:92px;"
                        disabled=move || busy.get() || chosen_items.get().is_empty()
                        on:click=on_snooze_click
                    >
                        "Snooze"
                    </button>
                </div>
            </footer>
        </main>
    }
}

pub fn mount_reminders() {
    leptos::mount::mount_to_body(RemindersApp);
}
