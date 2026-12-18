//! Leptos (CSR) Rust-WASM UI for the Classic Outlook Calendar workspace and
//! Appointment / Meeting Editor modal inside `index.html`.
//!
//! Replaces `apps/desktop/frontend/calendar.js` (802 lines) with compiled Rust/WASM.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use js_sys::{Date, Object, Reflect};
use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;

use crate::tauri::{self, ConnectedAccountSummary};

struct CalendarHandles {
    on_activate: Rc<dyn Fn()>,
    refresh_events: Rc<dyn Fn()>,
    is_editor_open: Rc<dyn Fn() -> bool>,
    close_editor: Rc<dyn Fn()>,
    jump_to_iso_date: Rc<dyn Fn(String)>,
    open_new_meeting_with: Rc<dyn Fn(String, String)>,
}

thread_local! {
    static CALENDAR_HANDLES: RefCell<Option<CalendarHandles>> = const { RefCell::new(None) };
}

pub fn on_activate() {
    let f = CALENDAR_HANDLES.with(|slot| slot.borrow().as_ref().map(|h| Rc::clone(&h.on_activate)));
    if let Some(f) = f {
        f();
    }
}

pub fn refresh_events() {
    let f = CALENDAR_HANDLES.with(|slot| slot.borrow().as_ref().map(|h| Rc::clone(&h.refresh_events)));
    if let Some(f) = f {
        f();
    }
}

pub fn is_editor_open() -> bool {
    let f = CALENDAR_HANDLES.with(|slot| slot.borrow().as_ref().map(|h| Rc::clone(&h.is_editor_open)));
    f.map(|cb| cb()).unwrap_or(false)
}

pub fn close_editor() {
    let f = CALENDAR_HANDLES.with(|slot| slot.borrow().as_ref().map(|h| Rc::clone(&h.close_editor)));
    if let Some(f) = f {
        f();
    }
}

pub fn jump_to_iso_date(iso: String) {
    let f = CALENDAR_HANDLES.with(|slot| slot.borrow().as_ref().map(|h| Rc::clone(&h.jump_to_iso_date)));
    if let Some(f) = f {
        f(iso);
    }
}

pub fn open_new_meeting_with(email: String, name: String) {
    let f = CALENDAR_HANDLES.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|h| Rc::clone(&h.open_new_meeting_with))
    });
    if let Some(f) = f {
        f(email, name);
    }
}

const HOUR_HEIGHT: f64 = 48.0;
const DAY_NAMES_FULL: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const DAY_LETTERS: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

fn graph_cal_color(color: &str) -> &'static str {
    match color {
        "lightBlue" | "auto" => "#0078d4",
        "lightGreen" => "#107c10",
        "lightOrange" => "#ca5010",
        "lightGray" => "#605e5c",
        "lightYellow" => "#c19c00",
        "lightTeal" => "#038387",
        "lightPink" => "#c239b3",
        "lightBrown" => "#8e562e",
        "lightRed" => "#d13438",
        _ => "#0078d4",
    }
}

fn current_local_now_minutes() -> f64 {
    let now = Date::new_0();
    (now.get_hours() * 60 + now.get_minutes()) as f64
}

fn current_local_date_and_next_hours() -> (String, String, String) {
    let now = Date::new_0();
    let y = now.get_full_year();
    let m = now.get_month() + 1;
    let d = now.get_date();
    let next_hr = (now.get_hours() + 1) % 24;
    let end_hr = (next_hr + 1) % 24;
    (
        format!("{y:04}-{m:02}-{d:02}"),
        format!("{next_hr:02}:00"),
        format!("{end_hr:02}:00"),
    )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct EmailAddress {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    address: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct CalendarSummary {
    #[serde(default)]
    account_id: String,
    #[serde(default)]
    calendar_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    can_edit: bool,
    #[serde(default)]
    is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct CalendarEvent {
    #[serde(default)]
    account_id: String,
    #[serde(default)]
    event_id: String,
    #[serde(default)]
    calendar_id: Option<String>,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    start_iso: String,
    #[serde(default)]
    end_iso: String,
    #[serde(default)]
    is_all_day: bool,
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    organizer: Option<EmailAddress>,
    #[serde(default)]
    attendees: Vec<EmailAddress>,
    #[serde(default)]
    body_preview: Option<String>,
    #[serde(default)]
    body_text: Option<String>,
    #[serde(default)]
    show_as: Option<String>,
    #[serde(default)]
    is_reminder_on: Option<bool>,
    #[serde(default)]
    reminder_minutes_before_start: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct MiniDayCell {
    date_key: String,
    day_num: u32,
    other_month: bool,
    is_today: bool,
    is_selected: bool,
    in_range: bool,
    has_events: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct MiniMonthView {
    title: String,
    cells: Vec<MiniDayCell>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct MonthEventPill {
    event_index: usize,
    subject: String,
    #[serde(default)]
    is_all_day: bool,
    show_as_class: String,
    #[serde(default)]
    time_text: String,
    #[serde(default)]
    tooltip: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct MonthDayCell {
    date_key: String,
    day_label: String,
    other_month: bool,
    is_today: bool,
    is_selected: bool,
    is_weekend: bool,
    visible_events: Vec<MonthEventPill>,
    overflow_count: usize,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct TimedEventBlock {
    event_index: usize,
    subject: String,
    #[serde(default)]
    location: String,
    show_as_class: String,
    start_min: f64,
    end_min: f64,
    col: usize,
    total_cols: usize,
    #[serde(default)]
    time_text: String,
    #[serde(default)]
    tooltip: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct TimedDayColumn {
    date_key: String,
    dow_short: String,
    day_num: u32,
    is_today: bool,
    is_weekend: bool,
    all_day_events: Vec<MonthEventPill>,
    timed_events: Vec<TimedEventBlock>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct CalendarViewModel {
    anchor_date: String,
    mini_base_month: String,
    heading: String,
    fetch_start_iso: String,
    fetch_end_iso: String,
    work_start_min: u32,
    work_end_min: u32,
    mini_months: [MiniMonthView; 2],
    month_weeks: usize,
    month_cells: Vec<MonthDayCell>,
    timed_columns: Vec<TimedDayColumn>,
    events_count: usize,
}

#[derive(Debug, Deserialize)]
struct UiStateCalendar {
    #[serde(default)]
    calendar_mode: String,
}

#[derive(Debug, Serialize)]
struct UiStatePatchWrap {
    patch: CalendarModePatch,
}

#[derive(Debug, Serialize)]
struct CalendarModePatch {
    calendar_mode: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ComputeViewArgs {
    events: Vec<CalendarEvent>,
    mode: String,
    anchor_date: Option<String>,
    mini_base_month: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StepDatesArgs {
    mode: String,
    anchor_date: Option<String>,
    mini_base_month: Option<String>,
    dir: i32,
}

#[derive(Debug, Deserialize)]
struct CalendarSteppedDates {
    anchor_date: String,
    mini_base_month: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ShiftMiniMonthArgs {
    mini_base_month: Option<String>,
    delta: i32,
}

#[derive(Debug, Serialize)]
struct IsoArg {
    iso: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ListCalendarsArgs {
    account_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FetchEventsArgs {
    account_id: String,
    calendar_id: Option<String>,
    start_iso: String,
    end_iso: String,
}

#[derive(Debug, Serialize)]
struct FormatEventArgs {
    event: CalendarEvent,
}

#[derive(Debug, Deserialize)]
struct CalendarEventEditorFields {
    start_date: String,
    start_time: String,
    end_date: String,
    end_time: String,
}

#[derive(Debug, Serialize)]
struct CalendarFormInput {
    subject: String,
    start_date: String,
    start_time: String,
    end_date: String,
    end_time: String,
    is_all_day: bool,
    location: String,
    body_text: String,
    attendees_raw: String,
    show_as: String,
    reminder_value: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveEventFormArgs {
    account_id: String,
    calendar_id: Option<String>,
    event_id: Option<String>,
    form: CalendarFormInput,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeleteEventArgs {
    account_id: String,
    event_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PollRemindersArgs {
    open_if_due: bool,
}

#[derive(Debug, Clone, Default)]
struct NewEditorOpts {
    date_key: Option<String>,
    start_time: Option<String>,
    end_time: Option<String>,
    all_day: bool,
    is_meeting: bool,
    attendee_email: String,
    subject: String,
}

#[derive(Debug, Clone, Default)]
struct CalEditorState {
    open: bool,
    editing_event: Option<CalendarEvent>,
    is_meeting_mode: bool,
    show_attendees_row: bool,
    subject: String,
    attendees: String,
    location: String,
    start_date: String,
    start_time: String,
    end_date: String,
    end_time: String,
    is_all_day: bool,
    reminder: String,
    show_as: String,
    notes: String,
    error: String,
    saving: bool,
    deleting: bool,
}

#[component]
fn CalendarWorkspace() -> impl IntoView {
    let (view_mode, set_view_mode) = signal("month".to_string());
    let (anchor_date, set_anchor_date) = signal(Option::<String>::None);
    let (mini_base_month, set_mini_base_month) = signal(Option::<String>::None);
    let (view_model, set_view_model) = signal(Option::<CalendarViewModel>::None);
    let (render_seq, set_render_seq) = signal(0u64);
    let (ms_accounts, set_ms_accounts) = signal(Vec::<ConnectedAccountSummary>::new());
    let (selected_account_id, set_selected_account_id) = signal(Option::<String>::None);
    let (calendars, set_calendars) = signal(Vec::<CalendarSummary>::new());
    let (selected_calendar_id, set_selected_calendar_id) = signal(Option::<String>::None);
    let (selected_calendar_color, set_selected_calendar_color) = signal("#0078d4".to_string());
    let (events, set_events) = signal(Vec::<CalendarEvent>::new());
    let (is_loading, set_is_loading) = signal(false);
    let (now_minutes, set_now_minutes) = signal(current_local_now_minutes());
    let (editor, set_editor) = signal(CalEditorState::default());

    let timed_scroller_ref = NodeRef::<html::Div>::new();
    let subj_input_ref = NodeRef::<html::Input>::new();

    // Update the live red current-time line every 60 seconds.
    set_interval(
        move || set_now_minutes.set(current_local_now_minutes()),
        Duration::from_secs(60),
    );

    // Keep contextual Calendar ribbon mode buttons in `index.html` synced.
    Effect::new(move |_| {
        let mode = view_mode.get();
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        if let Ok(btns) = doc.query_selector_all(".cal-mode-rib") {
            for i in 0..btns.length() {
                if let Some(el) = btns.item(i).and_then(|n| n.dyn_into::<web_sys::Element>().ok()) {
                    let active = el.get_attribute("data-cal-mode").as_deref() == Some(mode.as_str());
                    let _ = el.class_list().toggle_with_force("active", active);
                }
            }
        }
    });

    // Scroll timed grid to 30 minutes before work start whenever mode/view updates.
    Effect::new(move |_| {
        let mode = view_mode.get();
        let vm = view_model.get();
        if mode != "month" {
            if let (Some(v), Some(scroller)) = (vm, timed_scroller_ref.get()) {
                let target = (((v.work_start_min as f64) - 30.0) / 60.0 * HOUR_HEIGHT).max(0.0);
                scroller.set_scroll_top(target as i32);
            }
        }
    });

    let compute_view_async = move |then_refresh: bool| {
        let next_seq = render_seq.get_untracked().wrapping_add(1);
        set_render_seq.set(next_seq);
        let evs = events.get_untracked();
        let mode = view_mode.get_untracked();
        let anchor = anchor_date.get_untracked();
        let mini = mini_base_month.get_untracked();

        spawn_local(async move {
            match tauri::invoke::<_, CalendarViewModel>(
                "compute_calendar_view",
                &ComputeViewArgs {
                    events: evs,
                    mode,
                    anchor_date: anchor,
                    mini_base_month: mini,
                },
            )
            .await
            {
                Ok(vm) => {
                    if render_seq.get_untracked() != next_seq {
                        return;
                    }
                    set_anchor_date.set(Some(vm.anchor_date.clone()));
                    set_mini_base_month.set(Some(vm.mini_base_month.clone()));
                    let fetch_start = vm.fetch_start_iso.clone();
                    let fetch_end = vm.fetch_end_iso.clone();
                    let ev_count = vm.events_count;
                    set_view_model.set(Some(vm));
                    if selected_account_id.get_untracked().is_some() {
                        tauri::oo_set_items_status(&format!("Events: {ev_count}"));
                    }
                    if then_refresh {
                        if let Some(acct_id) = selected_account_id.get_untracked() {
                            if !is_loading.get_untracked() {
                                set_is_loading.set(true);
                                tauri::oo_set_status("Loading calendar events…");
                                let cal_id = selected_calendar_id.get_untracked();
                                match tauri::invoke::<_, Vec<CalendarEvent>>(
                                    "fetch_calendar_events",
                                    &FetchEventsArgs {
                                        account_id: acct_id,
                                        calendar_id: cal_id,
                                        start_iso: fetch_start,
                                        end_iso: fetch_end,
                                    },
                                )
                                .await
                                {
                                    Ok(fetched) => {
                                        let n = fetched.len();
                                        set_events.set(fetched);
                                        tauri::oo_set_status(&format!(
                                            "Calendar updated ({n} event{} in range)",
                                            if n == 1 { "" } else { "s" }
                                        ));
                                        // Recompute view with fresh events (without triggering another fetch).
                                        let seq2 = render_seq.get_untracked().wrapping_add(1);
                                        set_render_seq.set(seq2);
                                        if let Ok(vm2) = tauri::invoke::<_, CalendarViewModel>(
                                            "compute_calendar_view",
                                            &ComputeViewArgs {
                                                events: events.get_untracked(),
                                                mode: view_mode.get_untracked(),
                                                anchor_date: anchor_date.get_untracked(),
                                                mini_base_month: mini_base_month.get_untracked(),
                                            },
                                        )
                                        .await
                                        {
                                            if render_seq.get_untracked() == seq2 {
                                                let cnt = vm2.events_count;
                                                set_view_model.set(Some(vm2));
                                                tauri::oo_set_items_status(&format!("Events: {cnt}"));
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        tauri::oo_log(&format!("Calendar refresh failed: {e}"), "err");
                                        if let Ok(cached) =
                                            tauri::invoke_no_args::<Vec<CalendarEvent>>("get_calendar_events").await
                                        {
                                            set_events.set(cached);
                                            if let Ok(vm2) = tauri::invoke::<_, CalendarViewModel>(
                                                "compute_calendar_view",
                                                &ComputeViewArgs {
                                                    events: events.get_untracked(),
                                                    mode: view_mode.get_untracked(),
                                                    anchor_date: anchor_date.get_untracked(),
                                                    mini_base_month: mini_base_month.get_untracked(),
                                                },
                                            )
                                            .await
                                            {
                                                set_view_model.set(Some(vm2));
                                            }
                                        }
                                    }
                                }
                                set_is_loading.set(false);
                            }
                        }
                    }
                }
                Err(e) => {
                    tauri::oo_log(&format!("Calendar view computation failed: {e}"), "err");
                }
            }
        });
    };

    let load_calendars_and_refresh = move || {
        let Some(acct_id) = selected_account_id.get_untracked() else {
            set_calendars.set(Vec::new());
            set_selected_calendar_id.set(None);
            set_events.set(Vec::new());
            compute_view_async(false);
            return;
        };
        spawn_local(async move {
            match tauri::invoke::<_, Vec<CalendarSummary>>(
                "list_calendars",
                &ListCalendarsArgs {
                    account_id: acct_id,
                },
            )
            .await
            {
                Ok(list) => {
                    let def = list
                        .iter()
                        .find(|c| c.is_default)
                        .or_else(|| list.first())
                        .cloned();
                    let cur = selected_calendar_id.get_untracked();
                    if cur
                        .as_deref()
                        .map(|id| !list.iter().any(|c| c.calendar_id == id))
                        .unwrap_or(true)
                    {
                        set_selected_calendar_id.set(def.as_ref().map(|c| c.calendar_id.clone()));
                        set_selected_calendar_color.set(
                            def.as_ref()
                                .map(|c| graph_cal_color(&c.color).to_string())
                                .unwrap_or_else(|| "#0078d4".to_string()),
                        );
                    }
                    set_calendars.set(list);
                }
                Err(e) => {
                    tauri::oo_log(&format!("Could not list calendars: {e}"), "warn");
                    set_calendars.set(Vec::new());
                }
            }
            compute_view_async(true);
        });
    };

    let set_mode_and_refresh = move |mode: String| {
        set_view_mode.set(mode.clone());
        if mode != "next7" {
            let m = mode;
            spawn_local(async move {
                let _ = tauri::invoke_unit(
                    "update_ui_state",
                    &UiStatePatchWrap {
                        patch: CalendarModePatch { calendar_mode: m },
                    },
                )
                .await;
            });
        }
        compute_view_async(true);
    };

    let step_range = move |dir: i32| {
        let mode = view_mode.get_untracked();
        let anchor = anchor_date.get_untracked();
        let mini = mini_base_month.get_untracked();
        spawn_local(async move {
            if let Ok(stepped) = tauri::invoke::<_, CalendarSteppedDates>(
                "step_calendar_view_dates",
                &StepDatesArgs {
                    mode,
                    anchor_date: anchor,
                    mini_base_month: mini,
                    dir,
                },
            )
            .await
            {
                set_anchor_date.set(Some(stepped.anchor_date));
                set_mini_base_month.set(Some(stepped.mini_base_month));
                compute_view_async(true);
            }
        });
    };

    let go_today = move || {
        set_anchor_date.set(None);
        set_mini_base_month.set(None);
        compute_view_async(true);
    };

    let shift_mini_month = move |delta: i32| {
        let base = mini_base_month.get_untracked();
        spawn_local(async move {
            if let Ok(next_base) = tauri::invoke::<_, String>(
                "shift_calendar_mini_month",
                &ShiftMiniMonthArgs {
                    mini_base_month: base,
                    delta,
                },
            )
            .await
            {
                set_mini_base_month.set(Some(next_base));
                compute_view_async(true);
            }
        });
    };

    let populate_accounts = move || -> bool {
        let accts: Vec<ConnectedAccountSummary> = tauri::oo_get_connected_accounts()
            .into_iter()
            .filter(|a| a.provider == "microsoft")
            .collect();
        if accts.is_empty() {
            set_ms_accounts.set(Vec::new());
            set_selected_account_id.set(None);
            return false;
        }
        let cur = selected_account_id.get_untracked();
        let chosen = if cur
            .as_deref()
            .map(|id| accts.iter().any(|a| a.id == id))
            .unwrap_or(false)
        {
            cur
        } else {
            Some(accts[0].id.clone())
        };
        set_ms_accounts.set(accts);
        set_selected_account_id.set(chosen);
        true
    };

    let open_new_editor = move |opts: NewEditorOpts| {
        if selected_account_id.get_untracked().is_none() {
            populate_accounts();
        }
        if selected_account_id.get_untracked().is_none() {
            tauri::oo_log(
                "Connect a Microsoft account in File → Account Information first.",
                "warn",
            );
            return;
        }
        let (today_key, next_hr, end_hr) = current_local_date_and_next_hours();
        let fallback_date = opts
            .date_key
            .or_else(|| anchor_date.get_untracked())
            .unwrap_or(today_key);
        let start_time = opts.start_time.unwrap_or(next_hr);
        let end_time = opts.end_time.unwrap_or(end_hr);
        let def_rem = tauri::oo_default_calendar_reminder_mins();

        set_editor.set(CalEditorState {
            open: true,
            editing_event: None,
            is_meeting_mode: opts.is_meeting,
            show_attendees_row: opts.is_meeting || !opts.attendee_email.is_empty(),
            subject: opts.subject,
            attendees: opts.attendee_email,
            location: String::new(),
            start_date: fallback_date.clone(),
            start_time,
            end_date: fallback_date,
            end_time,
            is_all_day: opts.all_day,
            reminder: def_rem.to_string(),
            show_as: "busy".to_string(),
            notes: String::new(),
            error: String::new(),
            saving: false,
            deleting: false,
        });
        if let Some(inp) = subj_input_ref.get_untracked() {
            let _ = inp.focus();
        }
    };

    let open_editor_for_event = move |ev: CalendarEvent| {
        spawn_local(async move {
            let Ok(fields) = tauri::invoke::<_, CalendarEventEditorFields>(
                "format_calendar_event_for_editor",
                &FormatEventArgs { event: ev.clone() },
            )
            .await
            else {
                return;
            };
            let has_atts = !ev.attendees.is_empty();
            let att_str = ev
                .attendees
                .iter()
                .map(|a| a.address.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("; ");
            let reminder = if ev.is_reminder_on == Some(false) {
                "none".to_string()
            } else {
                ev.reminder_minutes_before_start.unwrap_or(15).to_string()
            };
            let notes = ev
                .body_text
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| ev.body_preview.clone())
                .unwrap_or_default();
            set_editor.set(CalEditorState {
                open: true,
                is_meeting_mode: has_atts,
                show_attendees_row: true,
                subject: ev.subject.clone(),
                attendees: att_str,
                location: ev.location.clone().unwrap_or_default(),
                start_date: fields.start_date,
                start_time: fields.start_time,
                end_date: fields.end_date,
                end_time: fields.end_time,
                is_all_day: ev.is_all_day,
                reminder,
                show_as: ev.show_as.clone().unwrap_or_else(|| "busy".to_string()),
                notes,
                editing_event: Some(ev),
                error: String::new(),
                saving: false,
                deleting: false,
            });
            if let Some(inp) = subj_input_ref.get_untracked() {
                let _ = inp.focus();
            }
        });
    };

    let close_editor = move || {
        set_editor.update(|ed| {
            ed.open = false;
            ed.editing_event = None;
        });
    };

    let on_save_editor = move |_| {
        let ed = editor.get_untracked();
        if ed.saving {
            return;
        }
        let Some(acct_id) = selected_account_id.get_untracked() else {
            return;
        };
        let cal_id = selected_calendar_id.get_untracked();
        let is_edit = ed.editing_event.is_some();
        let event_id = ed.editing_event.as_ref().map(|e| e.event_id.clone());

        set_editor.update(|st| {
            st.saving = true;
            st.error.clear();
        });

        spawn_local(async move {
            match tauri::invoke::<_, CalendarEvent>(
                "save_calendar_event_form",
                &SaveEventFormArgs {
                    account_id: acct_id,
                    calendar_id: cal_id,
                    event_id,
                    form: CalendarFormInput {
                        subject: ed.subject,
                        start_date: ed.start_date,
                        start_time: ed.start_time,
                        end_date: ed.end_date,
                        end_time: ed.end_time,
                        is_all_day: ed.is_all_day,
                        location: ed.location,
                        body_text: ed.notes,
                        attendees_raw: ed.attendees,
                        show_as: if ed.show_as.is_empty() {
                            "busy".to_string()
                        } else {
                            ed.show_as
                        },
                        reminder_value: ed.reminder,
                    },
                },
            )
            .await
            {
                Ok(saved) => {
                    tauri::oo_log(
                        &if is_edit {
                            format!("Updated \"{}\".", saved.subject)
                        } else {
                            format!("Created \"{}\".", saved.subject)
                        },
                        "ok",
                    );
                    close_editor();
                    compute_view_async(true);
                    let _ = tauri::invoke_unit(
                        "poll_reminders_now",
                        &PollRemindersArgs { open_if_due: true },
                    )
                    .await;
                }
                Err(e) => {
                    set_editor.update(|st| st.error = e);
                }
            }
            set_editor.update(|st| st.saving = false);
        });
    };

    let on_delete_editor = move |_| {
        let ed = editor.get_untracked();
        let Some(ev) = ed.editing_event else {
            return;
        };
        if ed.deleting {
            return;
        }
        let title = if ev.subject.is_empty() {
            "(No title)".to_string()
        } else {
            ev.subject.clone()
        };
        let Some(acct_id) = selected_account_id.get_untracked() else {
            return;
        };
        let event_id = ev.event_id.clone();
        let subj = ev.subject.clone();

        spawn_local(async move {
            if !tauri::confirm_dialog(&format!("Delete \"{title}\" from your calendar?")).await {
                return;
            }
            set_editor.update(|st| st.deleting = true);
            match tauri::invoke_unit(
                "delete_calendar_event",
                &DeleteEventArgs {
                    account_id: acct_id,
                    event_id,
                },
            )
            .await
            {
                Ok(()) => {
                    tauri::oo_log(
                        &format!(
                            "Deleted \"{}\".",
                            if subj.is_empty() { "event" } else { subj.as_str() }
                        ),
                        "warn",
                    );
                    close_editor();
                    compute_view_async(true);
                }
                Err(e) => {
                    set_editor.update(|st| st.error = e);
                }
            }
            set_editor.update(|st| st.deleting = false);
        });
    };

    let on_activate = move || {
        populate_accounts();
        spawn_local(async move {
            if let Ok(ui) = tauri::invoke_no_args::<UiStateCalendar>("get_ui_state").await {
                if !ui.calendar_mode.is_empty() {
                    set_view_mode.set(ui.calendar_mode);
                }
            }
            let has_acct = populate_accounts();
            if has_acct {
                load_calendars_and_refresh();
            } else {
                compute_view_async(false);
            }
        });
    };

    let jump_to_iso_date = move |iso: String| {
        spawn_local(async move {
            if let Ok(Some(dk)) =
                tauri::invoke::<_, Option<String>>("iso_to_calendar_date_key", &IsoArg { iso }).await
            {
                let mini = if dk.len() >= 7 {
                    format!("{}-01", &dk[..7])
                } else {
                    dk.clone()
                };
                set_anchor_date.set(Some(dk));
                set_mini_base_month.set(Some(mini));
                set_view_mode.set("day".to_string());
            }
            let has_acct = populate_accounts();
            if has_acct {
                load_calendars_and_refresh();
            } else {
                compute_view_async(false);
            }
        });
    };

    let open_new_meeting_with = move |email: String, contact_name: String| {
        tauri::oo_switch_main_view("calendar");
        let has_acct = populate_accounts();
        if has_acct && calendars.get_untracked().is_empty() {
            load_calendars_and_refresh();
        }
        let prefill_subject = if email.trim().is_empty()
            && !contact_name.trim().is_empty()
            && contact_name != "(Unnamed)"
        {
            format!("Meeting with {}", contact_name.trim())
        } else {
            String::new()
        };
        open_new_editor(NewEditorOpts {
            is_meeting: true,
            attendee_email: email,
            subject: prefill_subject,
            ..NewEditorOpts::default()
        });
    };

    // Wire Calendar ribbon buttons living outside `#view-calendar` in `index.html`.
    if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
        if let Ok(btns) = doc.query_selector_all(".cal-mode-rib") {
            for i in 0..btns.length() {
                if let Some(el) = btns.item(i).and_then(|n| n.dyn_into::<web_sys::Element>().ok()) {
                    let mode_attr = el
                        .get_attribute("data-cal-mode")
                        .unwrap_or_else(|| "month".to_string());
                    let cb = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |_| {
                        set_mode_and_refresh(mode_attr.clone());
                    });
                    let _ = el.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                    cb.forget();
                }
            }
        }

        let bind_btn = |id: &str, mut f: Box<dyn FnMut()>| {
            if let Some(el) = doc.get_element_by_id(id) {
                let cb = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |_| f());
                let _ = el.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
                cb.forget();
            }
        };

        bind_btn(
            "rib-cal-new-appt",
            Box::new(move || open_new_editor(NewEditorOpts::default())),
        );
        bind_btn(
            "rib-cal-new-meeting",
            Box::new(move || {
                open_new_editor(NewEditorOpts {
                    is_meeting: true,
                    ..NewEditorOpts::default()
                })
            }),
        );
        bind_btn("rib-cal-today", Box::new(go_today));
        bind_btn(
            "rib-cal-next7",
            Box::new(move || {
                set_anchor_date.set(None);
                set_mode_and_refresh("next7".to_string());
            }),
        );
        bind_btn(
            "rib-cal-refresh",
            Box::new(move || {
                load_calendars_and_refresh();
                spawn_local(async move {
                    let _ = tauri::invoke_unit(
                        "poll_reminders_now",
                        &PollRemindersArgs { open_if_due: true },
                    )
                    .await;
                });
            }),
        );
        bind_btn(
            "rib-cal-reminders",
            Box::new(move || {
                spawn_local(async move {
                    if let Err(e) = tauri::invoke_unit_no_args("open_reminders_window").await {
                        tauri::oo_log(&format!("Reminders window error: {e}"), "err");
                    }
                });
            }),
        );
    }

    // Register typed Rust handles for `mail_shell` and `people`, plus keep `window.OOCalendar`
    // for external/E2E readiness checks.
    CALENDAR_HANDLES.with(|slot| {
        *slot.borrow_mut() = Some(CalendarHandles {
            on_activate: Rc::new(on_activate),
            refresh_events: Rc::new(move || compute_view_async(true)),
            is_editor_open: Rc::new(move || editor.get_untracked().open),
            close_editor: Rc::new(close_editor),
            jump_to_iso_date: Rc::new(jump_to_iso_date),
            open_new_meeting_with: Rc::new(open_new_meeting_with),
        });
    });

    {
        let api = Object::new();
        let on_act_cb = Closure::<dyn FnMut()>::new(on_activate);
        let refresh_cb = Closure::<dyn FnMut()>::new(move || compute_view_async(true));
        let is_open_cb = Closure::<dyn Fn() -> bool>::new(move || editor.get_untracked().open);
        let close_cb = Closure::<dyn FnMut()>::new(close_editor);
        let jump_cb = Closure::<dyn FnMut(String)>::new(jump_to_iso_date);
        let meet_cb = Closure::<dyn FnMut(JsValue, JsValue)>::new(
            move |email_val: JsValue, name_val: JsValue| {
                let email = email_val.as_string().unwrap_or_default();
                let name = name_val.as_string().unwrap_or_default();
                open_new_meeting_with(email, name);
            },
        );
        let _ = Reflect::set(&api, &JsValue::from_str("onActivate"), on_act_cb.as_ref());
        let _ = Reflect::set(&api, &JsValue::from_str("refreshEvents"), refresh_cb.as_ref());
        let _ = Reflect::set(&api, &JsValue::from_str("isEditorOpen"), is_open_cb.as_ref());
        let _ = Reflect::set(&api, &JsValue::from_str("closeEditor"), close_cb.as_ref());
        let _ = Reflect::set(&api, &JsValue::from_str("jumpToIsoDate"), jump_cb.as_ref());
        let _ = Reflect::set(
            &api,
            &JsValue::from_str("openNewMeetingWith"),
            meet_cb.as_ref(),
        );
        on_act_cb.forget();
        refresh_cb.forget();
        is_open_cb.forget();
        close_cb.forget();
        jump_cb.forget();
        meet_cb.forget();
        tauri::register_window_object("OOCalendar", &api);

        if let Some(ws) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("view-calendar"))
        {
            if !ws.class_list().contains("hidden") {
                on_activate();
            }
        }
    }

    let render_mini = move |idx: usize, show_nav: bool| {
        move || {
            let Some(vm) = view_model.get() else {
                return ().into_any();
            };
            let mini = vm.mini_months[idx].clone();
            view! {
                <div class="cal-mini-hdr">
                    {show_nav.then(|| view! {
                        <button
                            type="button"
                            class="cal-mini-nav"
                            title="Previous month"
                            on:click=move |_| shift_mini_month(-1)
                        >"‹"</button>
                    })}
                    <div class="cal-mini-title">{mini.title}</div>
                    {show_nav.then(|| view! {
                        <button
                            type="button"
                            class="cal-mini-nav"
                            title="Next month"
                            on:click=move |_| shift_mini_month(1)
                        >"›"</button>
                    })}
                </div>
                <div class="cal-mini-grid">
                    {DAY_LETTERS
                        .iter()
                        .map(|&dl| view! { <div class="cal-mini-dow">{dl}</div> })
                        .collect_view()}
                    {mini.cells.into_iter().map(|c| {
                        let dk = c.date_key.clone();
                        view! {
                            <button
                                type="button"
                                class="cal-mini-day"
                                class:other-month=c.other_month
                                class:is-today=c.is_today
                                class:is-selected=c.is_selected
                                class:in-range=(!c.is_selected && c.in_range)
                                class:has-events=c.has_events
                                on:click=move |_| {
                                    set_anchor_date.set(Some(dk.clone()));
                                    compute_view_async(true);
                                }
                            >
                                {c.day_num.to_string()}
                            </button>
                        }
                    }).collect_view()}
                </div>
            }
            .into_any()
        }
    };

    view! {
        // LEFT SIDEBAR: TWO MINI-MONTH CALENDARS + MY CALENDARS
        <aside class="cal-sidebar">
            <div class="cal-mini-stack">
                <div id="cal-mini-1" class="cal-mini-month">{render_mini(0, true)}</div>
                <div id="cal-mini-2" class="cal-mini-month">{render_mini(1, false)}</div>
            </div>
            <div class="cal-sidebar-divider"></div>
            <div class="cal-my-section">
                <div class="cal-section-title">"My Calendars"</div>
                <select
                    id="cal-account-select"
                    class="cal-account-select"
                    title="Select Microsoft account"
                    disabled=move || ms_accounts.get().is_empty()
                    prop:value=move || selected_account_id.get().unwrap_or_default()
                    on:change=move |ev: ev::Event| {
                        let val = event_target_value(&ev);
                        set_selected_account_id.set(if val.is_empty() { None } else { Some(val) });
                        set_selected_calendar_id.set(None);
                        load_calendars_and_refresh();
                    }
                >
                    <Show
                        when=move || !ms_accounts.get().is_empty()
                        fallback=|| view! { <option value="">"No Microsoft account"</option> }
                    >
                        <For
                            each=move || ms_accounts.get()
                            key=|a| a.id.clone()
                            children=move |acct| {
                                let label = if !acct.email.is_empty() {
                                    acct.email.clone()
                                } else {
                                    acct.display_name.clone()
                                };
                                view! { <option value=acct.id>{label}</option> }
                            }
                        />
                    </Show>
                </select>
                <div id="cal-calendars-list" class="cal-calendars-list">
                    {move || {
                        if selected_account_id.get().is_none() {
                            return view! { <div class="cal-sidebar-empty">"No Microsoft account connected."</div> }.into_any();
                        }
                        let list = calendars.get();
                        if list.is_empty() {
                            return view! { <div class="cal-sidebar-empty">"Calendar (Default)"</div> }.into_any();
                        }
                        let sel_cal = selected_calendar_id.get();
                        list.into_iter().map(|cal| {
                            let is_sel = match sel_cal.as_deref() {
                                Some(id) => cal.calendar_id == id,
                                None => cal.is_default,
                            };
                            let dot_color = graph_cal_color(&cal.color);
                            let cid = cal.calendar_id.clone();
                            let name = if cal.name.is_empty() { "Calendar".to_string() } else { cal.name };
                            let check_style = format!(
                                "background:{};border-color:{};",
                                if is_sel { dot_color } else { "transparent" },
                                dot_color
                            );
                            view! {
                                <button
                                    type="button"
                                    class="cal-list-item"
                                    class:active=is_sel
                                    on:click=move |_| {
                                        set_selected_calendar_id.set(Some(cid.clone()));
                                        set_selected_calendar_color.set(dot_color.to_string());
                                        compute_view_async(true);
                                    }
                                >
                                    <span class="cal-list-check" style=check_style>{if is_sel { "✓" } else { "" }}</span>
                                    <span class="cal-list-name">{name}</span>
                                </button>
                            }
                        }).collect_view().into_any()
                    }}
                </div>
            </div>
        </aside>

        // MAIN CALENDAR SURFACE
        <div class="cal-main">
            <div class="cal-toolbar">
                <div class="cal-toolbar-left">
                    <button id="btn-cal-today" class="btn btn-small" type="button" title="Go to Today" on:click=move |_| go_today()>"Today"</button>
                    <button id="btn-cal-prev" class="cal-nav-arrow" type="button" title="Previous" on:click=move |_| step_range(-1)>"‹"</button>
                    <button id="btn-cal-next" class="cal-nav-arrow" type="button" title="Next" on:click=move |_| step_range(1)>"›"</button>
                    <h2 id="cal-heading" class="cal-heading">
                        {move || view_model.get().map(|v| v.heading).unwrap_or_else(|| "Calendar".to_string())}
                    </h2>
                </div>
                <div class="cal-toolbar-right">
                    <div class="cal-view-pills" role="group" aria-label="Calendar view mode">
                        {[("day", "Day"), ("workweek", "Work Week"), ("week", "Week"), ("month", "Month")]
                            .into_iter()
                            .map(|(m, label)| {
                                view! {
                                    <button
                                        type="button"
                                        class="cal-view-pill"
                                        class:active=move || view_mode.get() == m
                                        on:click=move |_| set_mode_and_refresh(m.to_string())
                                    >
                                        {label}
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>
                </div>
            </div>

            <div id="cal-surface" class="cal-surface">
                {move || {
                    if selected_account_id.get().is_none() {
                        return view! {
                            <div class="empty-state">
                                "Sign in to a Microsoft 365 / Outlook.com account in "<strong>"File → Account Information"</strong>" to view and manage your Calendar."
                            </div>
                        }.into_any();
                    }
                    let Some(vm) = view_model.get() else {
                        return view! { <div class="empty-state">"Loading calendar…"</div> }.into_any();
                    };
                    let accent = selected_calendar_color.get();
                    let ev_list = events.get();

                    if view_mode.get() == "month" {
                        let rows_style = format!("grid-template-rows:repeat({}, minmax(0, 1fr));", vm.month_weeks);
                        view! {
                            <div class="cal-month-wrap">
                                <div class="cal-month-weekdays">
                                    {DAY_NAMES_FULL.iter().map(|&n| view! { <div class="cal-month-wd">{n}</div> }).collect_view()}
                                </div>
                                <div class="cal-month-grid" style=rows_style>
                                    {vm.month_cells.into_iter().map(|d| {
                                        let dk_click = d.date_key.clone();
                                        let dk_dbl = d.date_key.clone();
                                        let dk_more = d.date_key.clone();
                                        let accent_cell = accent.clone();
                                        let ev_cell = ev_list.clone();
                                        view! {
                                            <div
                                                class="cal-month-cell"
                                                class:other-month=d.other_month
                                                class:is-today=d.is_today
                                                class:is-selected=d.is_selected
                                                class:is-weekend=d.is_weekend
                                                on:click=move |_| {
                                                    set_anchor_date.set(Some(dk_click.clone()));
                                                    compute_view_async(false);
                                                }
                                                on:dblclick=move |_| {
                                                    open_new_editor(NewEditorOpts {
                                                        date_key: Some(dk_dbl.clone()),
                                                        start_time: Some("09:00".to_string()),
                                                        end_time: Some("10:00".to_string()),
                                                        ..NewEditorOpts::default()
                                                    });
                                                }
                                            >
                                                <div class="cal-month-day-row">
                                                    <span class="cal-month-day-num">{d.day_label}</span>
                                                </div>
                                                <div class="cal-month-events">
                                                    {d.visible_events.into_iter().map(|p| {
                                                        let target_ev = ev_cell.get(p.event_index).cloned();
                                                        let cls = format!(
                                                            "cal-month-pill {}{}",
                                                            p.show_as_class,
                                                            if p.is_all_day { " all-day" } else { "" }
                                                        );
                                                        let st = format!("--cal-accent:{accent_cell};");
                                                        view! {
                                                            <button
                                                                type="button"
                                                                class=cls
                                                                style=st
                                                                title=p.tooltip
                                                                on:click=move |e: ev::MouseEvent| {
                                                                    e.stop_propagation();
                                                                    if let Some(ev) = target_ev.clone() {
                                                                        open_editor_for_event(ev);
                                                                    }
                                                                }
                                                            >
                                                                {(!p.time_text.is_empty()).then(|| view! {
                                                                    <span class="cal-pill-time">{p.time_text}</span>
                                                                    " "
                                                                })}
                                                                <span class="cal-pill-subj">{p.subject}</span>
                                                            </button>
                                                        }
                                                    }).collect_view()}
                                                    {(d.overflow_count > 0).then(|| {
                                                        let more_txt = format!("+{} more", d.overflow_count);
                                                        view! {
                                                            <button
                                                                type="button"
                                                                class="cal-month-more"
                                                                on:click=move |e: ev::MouseEvent| {
                                                                    e.stop_propagation();
                                                                    set_anchor_date.set(Some(dk_more.clone()));
                                                                    set_mode_and_refresh("day".to_string());
                                                                }
                                                            >
                                                                {more_txt}
                                                            </button>
                                                        }
                                                    })}
                                                </div>
                                            </div>
                                        }
                                    }).collect_view()}
                                </div>
                            </div>
                        }.into_any()
                    } else {
                        let cols = vm.timed_columns;
                        let col_count = cols.len();
                        let grid_cols = format!("grid-template-columns:58px repeat({col_count}, minmax(0, 1fr));");
                        let body_style = format!(
                            "grid-template-columns:58px repeat({col_count}, minmax(0, 1fr));height:{}px;",
                            24.0 * HOUR_HEIGHT
                        );
                        let work_start = vm.work_start_min;
                        let work_end = vm.work_end_min;

                        view! {
                            <div class="cal-timed-wrap">
                                <div class="cal-timed-header" style=grid_cols.clone()>
                                    <div class="cal-time-gutter-hdr"></div>
                                    {cols.iter().map(|d| {
                                        let dk = d.date_key.clone();
                                        let dow = d.dow_short.clone();
                                        let num = d.day_num.to_string();
                                        let is_today = d.is_today;
                                        view! {
                                            <div
                                                class="cal-day-hdr"
                                                class:is-today=is_today
                                                on:click=move |_| {
                                                    set_anchor_date.set(Some(dk.clone()));
                                                    if view_mode.get_untracked() != "day" {
                                                        set_mode_and_refresh("day".to_string());
                                                    }
                                                }
                                            >
                                                <span class="cal-day-hdr-dow">{dow}</span>
                                                <span class="cal-day-hdr-num">{num}</span>
                                            </div>
                                        }
                                    }).collect_view()}
                                </div>

                                <div class="cal-allday-row" style=grid_cols>
                                    <div class="cal-allday-gutter">"All day"</div>
                                    {cols.iter().map(|d| {
                                        let dk = d.date_key.clone();
                                        let accent_ad = accent.clone();
                                        let ev_ad = ev_list.clone();
                                        let pills = d.all_day_events.clone();
                                        view! {
                                            <div
                                                class="cal-allday-cell"
                                                on:dblclick=move |_| {
                                                    open_new_editor(NewEditorOpts {
                                                        date_key: Some(dk.clone()),
                                                        all_day: true,
                                                        ..NewEditorOpts::default()
                                                    });
                                                }
                                            >
                                                {pills.into_iter().map(|p| {
                                                    let target_ev = ev_ad.get(p.event_index).cloned();
                                                    let cls = format!("cal-month-pill all-day {}", p.show_as_class);
                                                    let st = format!("--cal-accent:{accent_ad};");
                                                    view! {
                                                        <button
                                                            type="button"
                                                            class=cls
                                                            style=st
                                                            on:click=move |e: ev::MouseEvent| {
                                                                e.stop_propagation();
                                                                if let Some(ev) = target_ev.clone() {
                                                                    open_editor_for_event(ev);
                                                                }
                                                            }
                                                        >
                                                            {p.subject}
                                                        </button>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        }
                                    }).collect_view()}
                                </div>

                                <div node_ref=timed_scroller_ref class="cal-timed-scroll">
                                    <div class="cal-timed-body" style=body_style>
                                        <div class="cal-time-gutter">
                                            {(0u32..24).map(|h| {
                                                let st = format!("height:{}px;", HOUR_HEIGHT);
                                                let label = if h == 0 {
                                                    String::new()
                                                } else {
                                                    let suffix = if h >= 12 { "PM" } else { "AM" };
                                                    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
                                                    format!("{h12} {suffix}")
                                                };
                                                view! {
                                                    <div class="cal-hour-label" style=st>
                                                        {(!label.is_empty()).then(|| view! { <span>{label}</span> })}
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>

                                        {cols.into_iter().map(|d| {
                                            let is_today = d.is_today;
                                            let is_weekend = d.is_weekend;
                                            let dk_col = d.date_key.clone();
                                            let accent_col = accent.clone();
                                            let ev_col = ev_list.clone();
                                            view! {
                                                <div class="cal-day-col" class:is-today=is_today>
                                                    {(0u32..48).map(|slot| {
                                                        let slot_min = slot * 30;
                                                        let is_work = !is_weekend && slot_min >= work_start && slot_min < work_end;
                                                        let cls = format!(
                                                            "cal-half-slot {}{}",
                                                            if slot % 2 == 0 { "hour-start" } else { "half-start" },
                                                            if is_work { " work-hour" } else { " off-hour" }
                                                        );
                                                        let st = format!("height:{}px;", HOUR_HEIGHT / 2.0);
                                                        let dk_slot = dk_col.clone();
                                                        view! {
                                                            <div
                                                                class=cls
                                                                style=st
                                                                on:dblclick=move |_| {
                                                                    let sh = slot_min / 60;
                                                                    let sm = slot_min % 60;
                                                                    let end_min = (slot_min + 30).min(23 * 60 + 59);
                                                                    let eh = end_min / 60;
                                                                    let em = end_min % 60;
                                                                    open_new_editor(NewEditorOpts {
                                                                        date_key: Some(dk_slot.clone()),
                                                                        start_time: Some(format!("{sh:02}:{sm:02}")),
                                                                        end_time: Some(format!("{eh:02}:{em:02}")),
                                                                        ..NewEditorOpts::default()
                                                                    });
                                                                }
                                                            ></div>
                                                        }
                                                    }).collect_view()}

                                                    {d.timed_events.into_iter().map(|item| {
                                                        let target_ev = ev_col.get(item.event_index).cloned();
                                                        let top_px = (item.start_min / 60.0) * HOUR_HEIGHT;
                                                        let height_px = (((item.end_min - item.start_min) / 60.0) * HOUR_HEIGHT - 2.0).max(20.0);
                                                        let total_cols = item.total_cols.max(1) as f64;
                                                        let width_pct = 100.0 / total_cols;
                                                        let left_pct = (item.col as f64) * width_pct;
                                                        let cls = format!("cal-timed-event {}", item.show_as_class);
                                                        let st = format!(
                                                            "--cal-accent:{accent_col};top:{top_px}px;height:{height_px}px;left:calc({left_pct}% + 2px);width:calc({width_pct}% - 5px);"
                                                        );
                                                        let show_time = height_px >= 34.0 && !item.time_text.is_empty();
                                                        let show_loc = height_px >= 50.0 && !item.location.is_empty();
                                                        view! {
                                                            <button
                                                                type="button"
                                                                class=cls
                                                                style=st
                                                                title=item.tooltip
                                                                on:click=move |e: ev::MouseEvent| {
                                                                    e.stop_propagation();
                                                                    if let Some(ev) = target_ev.clone() {
                                                                        open_editor_for_event(ev);
                                                                    }
                                                                }
                                                            >
                                                                <div class="cal-ev-title">{item.subject}</div>
                                                                {show_time.then(|| view! { <div class="cal-ev-meta">{item.time_text}</div> })}
                                                                {show_loc.then(|| view! { <div class="cal-ev-meta">{item.location}</div> })}
                                                            </button>
                                                        }
                                                    }).collect_view()}

                                                    {is_today.then(|| view! {
                                                        <div
                                                            class="cal-now-line"
                                                            style:top=move || format!("{}px", (now_minutes.get() / 60.0) * HOUR_HEIGHT)
                                                        ></div>
                                                    })}
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                </div>
                            </div>
                        }.into_any()
                    }
                }}
            </div>
        </div>

        // APPOINTMENT / MEETING EDITOR MODAL
        <div
            id="cal-editor-modal"
            class="modal-backdrop"
            class:hidden=move || !editor.get().open
            role="dialog"
            aria-modal="true"
            aria-labelledby="cal-ed-title"
            on:click=move |ev: ev::MouseEvent| {
                if ev.target() == ev.current_target() {
                    close_editor();
                }
            }
        >
            <div class="modal-card cal-ed-card">
                <div class="modal-header">
                    <div class="about-title" id="cal-ed-title">
                        {move || {
                            let ed = editor.get();
                            match (ed.editing_event.is_some(), ed.is_meeting_mode) {
                                (true, true) => "Edit Meeting",
                                (true, false) => "Edit Appointment",
                                (false, true) => "New Meeting",
                                (false, false) => "New Appointment",
                            }
                        }}
                    </div>
                    <button id="btn-cal-ed-x" class="search-icon-btn" type="button" title="Close (Esc)" on:click=move |_| close_editor()>"✕"</button>
                </div>
                <div class="modal-body cal-ed-body">
                    <div class="cal-ed-row">
                        <label for="cal-ed-subject">"Title"</label>
                        <input
                            id="cal-ed-subject"
                            node_ref=subj_input_ref
                            type="text"
                            placeholder="Add a title"
                            autocomplete="off"
                            prop:value=move || editor.get().subject
                            on:input=move |ev: ev::Event| {
                                let v = event_target_value(&ev);
                                set_editor.update(|st| st.subject = v);
                            }
                        />
                    </div>
                    <div
                        id="cal-ed-attendees-row"
                        class="cal-ed-row"
                        class:hidden=move || !editor.get().show_attendees_row
                    >
                        <label for="cal-ed-attendees">"Required"</label>
                        <input
                            id="cal-ed-attendees"
                            type="text"
                            placeholder="Invite attendees (e.g. alice@example.com; bob@example.com)"
                            autocomplete="off"
                            prop:value=move || editor.get().attendees
                            on:input=move |ev: ev::Event| {
                                let v = event_target_value(&ev);
                                set_editor.update(|st| st.attendees = v);
                            }
                        />
                    </div>
                    <div class="cal-ed-row">
                        <label for="cal-ed-location">"Location"</label>
                        <input
                            id="cal-ed-location"
                            type="text"
                            placeholder="Add a location or online meeting link"
                            autocomplete="off"
                            prop:value=move || editor.get().location
                            on:input=move |ev: ev::Event| {
                                let v = event_target_value(&ev);
                                set_editor.update(|st| st.location = v);
                            }
                        />
                    </div>
                    <div class="cal-ed-row cal-ed-datetime-row">
                        <label for="cal-ed-start-date">"Start time"</label>
                        <div class="cal-ed-dt-controls">
                            <input
                                id="cal-ed-start-date"
                                type="date"
                                prop:value=move || editor.get().start_date
                                on:input=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|st| st.start_date = v);
                                }
                            />
                            <input
                                id="cal-ed-start-time"
                                type="time"
                                step="900"
                                disabled=move || editor.get().is_all_day
                                prop:value=move || editor.get().start_time
                                on:input=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|st| st.start_time = v);
                                }
                            />
                            <label class="cal-ed-allday-lbl">
                                <input
                                    id="cal-ed-allday"
                                    type="checkbox"
                                    prop:checked=move || editor.get().is_all_day
                                    on:change=move |ev: ev::Event| {
                                        let checked = event_target_checked(&ev);
                                        set_editor.update(|st| st.is_all_day = checked);
                                    }
                                />
                                " All day event"
                            </label>
                        </div>
                    </div>
                    <div class="cal-ed-row cal-ed-datetime-row">
                        <label for="cal-ed-end-date">"End time"</label>
                        <div class="cal-ed-dt-controls">
                            <input
                                id="cal-ed-end-date"
                                type="date"
                                prop:value=move || editor.get().end_date
                                on:input=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|st| st.end_date = v);
                                }
                            />
                            <input
                                id="cal-ed-end-time"
                                type="time"
                                step="900"
                                disabled=move || editor.get().is_all_day
                                prop:value=move || editor.get().end_time
                                on:input=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|st| st.end_time = v);
                                }
                            />
                        </div>
                    </div>
                    <div class="cal-ed-row cal-ed-two-col">
                        <div class="cal-ed-sub">
                            <label for="cal-ed-reminder">"Reminder"</label>
                            <select
                                id="cal-ed-reminder"
                                prop:value=move || editor.get().reminder
                                on:change=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|st| st.reminder = v);
                                }
                            >
                                <option value="none">"None"</option>
                                <option value="0">"0 minutes"</option>
                                <option value="5">"5 minutes"</option>
                                <option value="10">"10 minutes"</option>
                                <option value="15" selected>"15 minutes"</option>
                                <option value="30">"30 minutes"</option>
                                <option value="60">"1 hour"</option>
                                <option value="120">"2 hours"</option>
                                <option value="1440">"1 day"</option>
                                <option value="10080">"1 week"</option>
                            </select>
                        </div>
                        <div class="cal-ed-sub">
                            <label for="cal-ed-showas">"Show As"</label>
                            <select
                                id="cal-ed-showas"
                                prop:value=move || editor.get().show_as
                                on:change=move |ev: ev::Event| {
                                    let v = event_target_value(&ev);
                                    set_editor.update(|st| st.show_as = v);
                                }
                            >
                                <option value="busy" selected>"Busy"</option>
                                <option value="free">"Free"</option>
                                <option value="tentative">"Tentative"</option>
                                <option value="workingElsewhere">"Working Elsewhere"</option>
                                <option value="oof">"Out of Office"</option>
                            </select>
                        </div>
                    </div>
                    <div class="cal-ed-notes-wrap">
                        <label for="cal-ed-notes">"Notes"</label>
                        <textarea
                            id="cal-ed-notes"
                            rows="5"
                            placeholder="Add agenda, notes, or dial-in details…"
                            prop:value=move || editor.get().notes
                            on:input=move |ev: ev::Event| {
                                let v = event_target_value(&ev);
                                set_editor.update(|st| st.notes = v);
                            }
                        ></textarea>
                    </div>
                    <div
                        id="cal-ed-error"
                        class="cal-ed-error"
                        class:hidden=move || editor.get().error.is_empty()
                    >
                        {move || editor.get().error}
                    </div>
                </div>
                <div class="modal-footer">
                    <button
                        id="btn-cal-ed-delete"
                        class="btn btn-danger"
                        class:hidden=move || editor.get().editing_event.is_none()
                        type="button"
                        disabled=move || editor.get().deleting
                        on:click=on_delete_editor
                    >
                        "Delete"
                    </button>
                    <span style="flex:1;"></span>
                    <button
                        id="btn-cal-ed-save"
                        class="btn btn-primary"
                        type="button"
                        style="min-width:110px;"
                        disabled=move || editor.get().saving
                        on:click=on_save_editor
                    >
                        "Save & Close"
                    </button>
                    <button
                        id="btn-cal-ed-cancel"
                        class="btn"
                        type="button"
                        style="min-width:82px;"
                        on:click=move |_| close_editor()
                    >
                        "Cancel"
                    </button>
                </div>
            </div>
        </div>
    }
}

pub fn mount_calendar() {
    let Some(container) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("view-calendar"))
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
    else {
        return;
    };
    container.set_inner_html("");
    leptos::mount::mount_to(container, CalendarWorkspace).forget();
}
