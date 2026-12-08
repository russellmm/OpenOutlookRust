//! Calendar grid, date math, overlap layout, and event input normalization (moved from `calendar.js`).
//!
//! Computes:
//! * Visible day ranges for `day`, `workweek`, `week`, `next7`, and `month` views.
//! * Dual mini-month 42-cell calendar matrices with event-dot markers and range highlights.
//! * Outlook-style heading strings and Graph fetch ISO ranges.
//! * Greedy overlap-column clustering for timed day columns (`col`, `total_cols`, `start_min`, `end_min`).
//! * Work-hours parsing and Graph all-day / timed ISO normalization.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::display::{format_short_time, parse_iso_datetime};
use crate::models::CalendarEvent;

const DAY_NAMES_FULL: [&str; 7] = [
    "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday",
];
const DAY_NAMES_SHORT: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const MONTH_NAMES: [&str; 12] = [
    "January", "February", "March", "April", "May", "June",
    "July", "August", "September", "October", "November", "December",
];
const MONTH_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CalendarViewMode {
    Day,
    WorkWeek,
    Week,
    Next7,
    #[default]
    Month,
}

impl CalendarViewMode {
    pub fn parse_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "day" => Self::Day,
            "workweek" => Self::WorkWeek,
            "week" => Self::Week,
            "next7" => Self::Next7,
            _ => Self::Month,
        }
    }
}

pub fn graph_calendar_color(color: &str) -> &'static str {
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

pub fn show_as_css_class(show_as: Option<&str>) -> &'static str {
    match show_as.unwrap_or("busy").trim().to_ascii_lowercase().as_str() {
        "free" => "ev-free",
        "tentative" => "ev-tentative",
        "oof" => "ev-oof",
        "workingelsewhere" => "ev-elsewhere",
        _ => "ev-busy",
    }
}

/// Parses `"HH:MM"` work start/end strings into `(start_min, end_min)`.
pub fn parse_work_hours(start_str: Option<&str>, end_str: Option<&str>) -> (u32, u32) {
    let parse_hm = |s: Option<&str>, fallback: u32| -> u32 {
        let Some(raw) = s.map(str::trim) else {
            return fallback;
        };
        let Some((h_str, m_str)) = raw.split_once(':') else {
            return fallback;
        };
        let (Ok(h), Ok(m)) = (h_str.parse::<u32>(), m_str.parse::<u32>()) else {
            return fallback;
        };
        if m >= 60 {
            return fallback;
        }
        (h * 60 + m).min(24 * 60)
    };
    let start_min = parse_hm(start_str, 8 * 60);
    let end_min = parse_hm(end_str, 17 * 60);
    let end_min = if end_min > start_min { end_min } else { 17 * 60 };
    (start_min, end_min)
}

pub fn format_date_key(d: NaiveDate) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}

pub fn parse_date_key(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()
}

/// Computes the ordered list of visible days for `mode` anchored at `anchor`.
pub fn visible_days(mode: CalendarViewMode, anchor: NaiveDate) -> Vec<NaiveDate> {
    match mode {
        CalendarViewMode::Day => vec![anchor],
        CalendarViewMode::WorkWeek => {
            let dow = anchor.weekday().num_days_from_sunday() as i64;
            let diff_to_mon = if dow == 0 { -6 } else { 1 - dow };
            let mon = anchor + Duration::days(diff_to_mon);
            (0..5).map(|i| mon + Duration::days(i)).collect()
        }
        CalendarViewMode::Week => {
            let dow = anchor.weekday().num_days_from_sunday() as i64;
            let sun = anchor - Duration::days(dow);
            (0..7).map(|i| sun + Duration::days(i)).collect()
        }
        CalendarViewMode::Next7 => (0..7).map(|i| anchor + Duration::days(i)).collect(),
        CalendarViewMode::Month => {
            let first = NaiveDate::from_ymd_opt(anchor.year(), anchor.month(), 1).unwrap_or(anchor);
            let first_dow = first.weekday().num_days_from_sunday() as i64;
            let grid_start = first - Duration::days(first_dow);
            let next_month_first = if anchor.month() == 12 {
                NaiveDate::from_ymd_opt(anchor.year() + 1, 1, 1)
            } else {
                NaiveDate::from_ymd_opt(anchor.year(), anchor.month() + 1, 1)
            }
            .unwrap_or(first);
            let days_in_month = (next_month_first - first).num_days();
            let total_weeks = ((first_dow + days_in_month) + 6) / 7;
            let total_days = total_weeks * 7;
            (0..total_days).map(|i| grid_start + Duration::days(i)).collect()
        }
    }
}

/// Steps `(anchor, mini_base_month)` backward (`dir = -1`) or forward (`dir = 1`).
pub fn step_calendar_range(
    mode: CalendarViewMode,
    anchor: NaiveDate,
    mini_base: NaiveDate,
    dir: i32,
) -> (NaiveDate, NaiveDate) {
    let shift_month = |y: i32, m: u32, delta: i32| -> NaiveDate {
        let total = y * 12 + (m as i32 - 1) + delta;
        let ny = total.div_euclid(12);
        let nm = (total.rem_euclid(12) + 1) as u32;
        NaiveDate::from_ymd_opt(ny, nm, 1).unwrap_or(anchor)
    };

    let (new_anchor, mut new_mini) = match mode {
        CalendarViewMode::Month => {
            let a = shift_month(anchor.year(), anchor.month(), dir);
            (a, a)
        }
        CalendarViewMode::Day => (anchor + Duration::days(i64::from(dir)), mini_base),
        _ => (anchor + Duration::days(i64::from(dir) * 7), mini_base),
    };

    let mini_ym = new_mini.year() * 12 + (new_mini.month() as i32 - 1);
    let anchor_ym = new_anchor.year() * 12 + (new_anchor.month() as i32 - 1);
    if anchor_ym < mini_ym || anchor_ym > mini_ym + 1 {
        new_mini = NaiveDate::from_ymd_opt(new_anchor.year(), new_anchor.month(), 1)
            .unwrap_or(new_anchor);
    }
    (new_anchor, new_mini)
}

/// Computes the wide fetch window `[start_iso, end_iso]` covering both visible grid and dual mini-months.
pub fn fetch_range_iso<Tz: TimeZone>(
    mode: CalendarViewMode,
    anchor: NaiveDate,
    mini_base: NaiveDate,
    tz: &Tz,
) -> (String, String) {
    let vis = visible_days(mode, anchor);
    let mini_start = NaiveDate::from_ymd_opt(mini_base.year(), mini_base.month(), 1)
        .unwrap_or(mini_base);
    let mini_end_next = {
        let total = mini_base.year() * 12 + (mini_base.month() as i32 - 1) + 2;
        NaiveDate::from_ymd_opt(total.div_euclid(12), (total.rem_euclid(12) + 1) as u32, 1)
            .unwrap_or(mini_base)
    };
    let mini_end = mini_end_next - Duration::days(1);

    let range_start = vis.first().copied().unwrap_or(anchor).min(mini_start) - Duration::days(1);
    let range_end = vis.last().copied().unwrap_or(anchor).max(mini_end) + Duration::days(2);

    let to_utc_iso = |d: NaiveDate| -> String {
        let naive = d.and_hms_opt(0, 0, 0).unwrap();
        let dt = tz
            .from_local_datetime(&naive)
            .earliest()
            .map(|l| l.with_timezone(&Utc))
            .unwrap_or_else(|| Utc.from_utc_datetime(&naive));
        dt.to_rfc3339()
    };
    (to_utc_iso(range_start), to_utc_iso(range_end))
}

/// Formats the classic Outlook calendar header string for `mode` and `visible`.
pub fn format_heading(mode: CalendarViewMode, anchor: NaiveDate, visible: &[NaiveDate]) -> String {
    match mode {
        CalendarViewMode::Month => {
            format!("{} {}", MONTH_NAMES[(anchor.month() - 1) as usize], anchor.year())
        }
        CalendarViewMode::Day => {
            let wd = DAY_NAMES_FULL[anchor.weekday().num_days_from_sunday() as usize];
            let mo = MONTH_NAMES[(anchor.month() - 1) as usize];
            format!("{wd}, {mo} {}, {}", anchor.day(), anchor.year())
        }
        _ => {
            let a = visible.first().copied().unwrap_or(anchor);
            let b = visible.last().copied().unwrap_or(anchor);
            if a.month() == b.month() && a.year() == b.year() {
                format!(
                    "{} {} \u{2013} {}, {}",
                    MONTH_NAMES[(a.month() - 1) as usize],
                    a.day(),
                    b.day(),
                    a.year()
                )
            } else if a.year() == b.year() {
                format!(
                    "{} {} \u{2013} {} {}, {}",
                    MONTH_SHORT[(a.month() - 1) as usize],
                    a.day(),
                    MONTH_SHORT[(b.month() - 1) as usize],
                    b.day(),
                    a.year()
                )
            } else {
                format!(
                    "{} {}, {} \u{2013} {} {}, {}",
                    MONTH_SHORT[(a.month() - 1) as usize],
                    a.day(),
                    a.year(),
                    MONTH_SHORT[(b.month() - 1) as usize],
                    b.day(),
                    b.year()
                )
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MiniDayCell {
    pub date_key: String,
    pub day_num: u32,
    pub other_month: bool,
    pub is_today: bool,
    pub is_selected: bool,
    pub in_range: bool,
    pub has_events: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MiniMonthView {
    pub title: String,
    pub cells: Vec<MiniDayCell>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MonthEventPill {
    pub event_index: usize,
    pub subject: String,
    pub location: String,
    pub is_all_day: bool,
    pub show_as_class: &'static str,
    pub time_text: String,
    pub tooltip: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MonthDayCell {
    pub date_key: String,
    pub day_label: String,
    pub other_month: bool,
    pub is_today: bool,
    pub is_selected: bool,
    pub is_weekend: bool,
    pub visible_events: Vec<MonthEventPill>,
    pub overflow_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TimedEventBlock {
    pub event_index: usize,
    pub subject: String,
    pub location: String,
    pub show_as_class: &'static str,
    pub start_min: f64,
    pub end_min: f64,
    pub col: usize,
    pub total_cols: usize,
    pub time_text: String,
    pub tooltip: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TimedDayColumn {
    pub date_key: String,
    pub dow_short: &'static str,
    pub day_num: u32,
    pub is_today: bool,
    pub is_weekend: bool,
    pub all_day_events: Vec<MonthEventPill>,
    pub timed_events: Vec<TimedEventBlock>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CalendarViewModel {
    pub mode: CalendarViewMode,
    pub anchor_date: String,
    pub mini_base_month: String,
    pub heading: String,
    pub fetch_start_iso: String,
    pub fetch_end_iso: String,
    pub work_start_min: u32,
    pub work_end_min: u32,
    pub mini_months: [MiniMonthView; 2],
    pub month_weeks: usize,
    pub month_cells: Vec<MonthDayCell>,
    pub timed_columns: Vec<TimedDayColumn>,
    pub events_count: usize,
}

/// Checks if an event falls on `day` in `tz`.
fn event_span_in_tz<Tz: TimeZone>(ev: &CalendarEvent, tz: &Tz) -> Option<(DateTime<Tz>, DateTime<Tz>)> {
    let s = parse_iso_datetime(&ev.start_iso)?.with_timezone(tz);
    let e = parse_iso_datetime(&ev.end_iso)
        .map(|d| d.with_timezone(tz))
        .unwrap_or_else(|| s.clone() + Duration::minutes(30));
    Some((s, e))
}

fn event_occurs_on_day<Tz: TimeZone>(
    ev: &CalendarEvent,
    s: &DateTime<Tz>,
    e: &DateTime<Tz>,
    day: NaiveDate,
    tz: &Tz,
) -> bool {
    if ev.is_all_day {
        let s_day = s.date_naive();
        let e_day = e.date_naive();
        let effective_end = if e_day > s_day {
            e_day
        } else {
            s_day + Duration::days(1)
        };
        return day >= s_day && day < effective_end;
    }
    let day_start_naive = day.and_hms_opt(0, 0, 0).unwrap();
    let day_end_naive = (day + Duration::days(1)).and_hms_opt(0, 0, 0).unwrap();
    let day_start = tz
        .from_local_datetime(&day_start_naive)
        .earliest()
        .unwrap_or_else(|| s.clone());
    let day_end = tz
        .from_local_datetime(&day_end_naive)
        .earliest()
        .unwrap_or_else(|| day_start.clone() + Duration::days(1));
    s < &day_end && e > &day_start
}

/// Greedy overlap-column layout for timed events on a single day.
pub fn layout_timed_events<Tz: TimeZone>(
    day_events: &[(usize, &CalendarEvent, DateTime<Tz>, DateTime<Tz>)],
    day: NaiveDate,
    tz: &Tz,
) -> Vec<TimedEventBlock> {
    let day_start_naive = day.and_hms_opt(0, 0, 0).unwrap();
    let day_end_naive = (day + Duration::days(1)).and_hms_opt(0, 0, 0).unwrap();
    let Some(day_start_dt) = tz.from_local_datetime(&day_start_naive).earliest() else {
        return Vec::new();
    };
    let day_end_dt = tz
        .from_local_datetime(&day_end_naive)
        .earliest()
        .unwrap_or_else(|| day_start_dt.clone() + Duration::days(1));

    let day_start_ms = day_start_dt.timestamp_millis();
    let day_end_ms = day_end_dt.timestamp_millis();

    let mut items: Vec<TimedEventBlock> = day_events
        .iter()
        .map(|(idx, ev, s, e)| {
            let s_ms = s.timestamp_millis();
            let e_ms = e.timestamp_millis();
            let clamped_start = s_ms.max(day_start_ms);
            let clamped_end = e_ms.max(clamped_start + 15 * 60_000).min(day_end_ms);
            let start_min = (clamped_start - day_start_ms) as f64 / 60_000.0;
            let end_min = ((clamped_end - day_start_ms) as f64 / 60_000.0).max(start_min + 20.0);
            let subj = if ev.subject.trim().is_empty() {
                "(No title)".to_string()
            } else {
                ev.subject.clone()
            };
            let loc = ev.location.clone().unwrap_or_default();
            let time_text = format!(
                "{} \u{2013} {}",
                format_short_time(s.hour(), s.minute()),
                format_short_time(e.hour(), e.minute())
            );
            let tooltip = if loc.is_empty() {
                format!("{subj}\n{time_text}")
            } else {
                format!("{subj}\n{time_text}\nLocation: {loc}")
            };
            TimedEventBlock {
                event_index: *idx,
                subject: subj,
                location: loc,
                show_as_class: show_as_css_class(ev.show_as.as_deref()),
                start_min,
                end_min,
                col: 0,
                total_cols: 1,
                time_text,
                tooltip,
            }
        })
        .collect();

    items.sort_by(|a, b| {
        a.start_min
            .total_cmp(&b.start_min)
            .then_with(|| b.end_min.total_cmp(&a.end_min))
    });

    // Greedy overlap clusters
    let flush_cluster = |slice: &mut [TimedEventBlock]| {
        if slice.is_empty() {
            return;
        }
        let mut col_ends: Vec<f64> = Vec::new();
        for item in slice.iter_mut() {
            let mut placed = None;
            for (c, end) in col_ends.iter_mut().enumerate() {
                if *end <= item.start_min {
                    *end = item.end_min;
                    placed = Some(c);
                    break;
                }
            }
            let col = match placed {
                Some(c) => c,
                None => {
                    let c = col_ends.len();
                    col_ends.push(item.end_min);
                    c
                }
            };
            item.col = col;
        }
        let total = col_ends.len().max(1);
        for item in slice.iter_mut() {
            item.total_cols = total;
        }
    };

    let mut cluster_start = 0usize;
    let mut cluster_end_min = -1.0_f64;
    for i in 0..items.len() {
        if i > cluster_start && items[i].start_min >= cluster_end_min {
            flush_cluster(&mut items[cluster_start..i]);
            cluster_start = i;
            cluster_end_min = -1.0;
        }
        if items[i].end_min > cluster_end_min {
            cluster_end_min = items[i].end_min;
        }
    }
    if cluster_start < items.len() {
        flush_cluster(&mut items[cluster_start..]);
    }

    items
}

/// Builds the full [`CalendarViewModel`] for `events` in timezone `tz`.
#[allow(clippy::too_many_arguments)]
pub fn build_calendar_view<Tz: TimeZone>(
    events: &[CalendarEvent],
    mode: CalendarViewMode,
    anchor: NaiveDate,
    mini_base: NaiveDate,
    today: NaiveDate,
    work_start: Option<&str>,
    work_end: Option<&str>,
    tz: &Tz,
) -> CalendarViewModel {
    let (work_start_min, work_end_min) = parse_work_hours(work_start, work_end);
    let vis = visible_days(mode, anchor);
    let visible_keys: HashSet<String> = vis.iter().map(|d| format_date_key(*d)).collect();
    let heading = format_heading(mode, anchor, &vis);
    let (fetch_start_iso, fetch_end_iso) = fetch_range_iso(mode, anchor, mini_base, tz);

    let parsed: Vec<(usize, &CalendarEvent, DateTime<Tz>, DateTime<Tz>)> = events
        .iter()
        .enumerate()
        .filter_map(|(i, ev)| {
            let (s, e) = event_span_in_tz(ev, tz)?;
            Some((i, ev, s, e))
        })
        .collect();

    // Event-dot set for mini-month calendars
    let mut event_days: HashSet<String> = HashSet::new();
    for &(_, ev, ref s, ref e) in &parsed {
        let mut cur = s.date_naive();
        let end_limit = if ev.is_all_day {
            e.date_naive() - Duration::days(1)
        } else {
            e.date_naive()
        };
        let max_span = cur + Duration::days(31);
        let stop = end_limit.max(cur).min(max_span);
        while cur <= stop {
            event_days.insert(format_date_key(cur));
            cur += Duration::days(1);
        }
    }

    let build_mini = |m_first: NaiveDate| -> MiniMonthView {
        let first = NaiveDate::from_ymd_opt(m_first.year(), m_first.month(), 1).unwrap_or(m_first);
        let start = first - Duration::days(first.weekday().num_days_from_sunday() as i64);
        let title = format!("{} {}", MONTH_NAMES[(first.month() - 1) as usize], first.year());
        let mut cells = Vec::with_capacity(42);
        for i in 0..42 {
            let d = start + Duration::days(i);
            let dk = format_date_key(d);
            cells.push(MiniDayCell {
                other_month: d.month() != first.month(),
                is_today: d == today,
                is_selected: d == anchor,
                in_range: mode != CalendarViewMode::Month
                    && d != anchor
                    && visible_keys.contains(&dk),
                has_events: event_days.contains(&dk),
                day_num: d.day(),
                date_key: dk,
            });
        }
        MiniMonthView { title, cells }
    };

    let mini1_first =
        NaiveDate::from_ymd_opt(mini_base.year(), mini_base.month(), 1).unwrap_or(mini_base);
    let mini2_first = if mini1_first.month() == 12 {
        NaiveDate::from_ymd_opt(mini1_first.year() + 1, 1, 1).unwrap_or(mini1_first)
    } else {
        NaiveDate::from_ymd_opt(mini1_first.year(), mini1_first.month() + 1, 1)
            .unwrap_or(mini1_first)
    };
    let mini_months = [build_mini(mini1_first), build_mini(mini2_first)];

    let make_pill = |idx: usize, ev: &CalendarEvent, s: &DateTime<Tz>| -> MonthEventPill {
        let subj = if ev.subject.trim().is_empty() {
            "(No title)".to_string()
        } else {
            ev.subject.clone()
        };
        let loc = ev.location.clone().unwrap_or_default();
        let time_text = if ev.is_all_day {
            String::new()
        } else {
            format_short_time(s.hour(), s.minute())
        };
        let tooltip = if loc.is_empty() {
            subj.clone()
        } else {
            format!("{subj}\nLocation: {loc}")
        };
        MonthEventPill {
            event_index: idx,
            subject: subj,
            location: loc,
            is_all_day: ev.is_all_day,
            show_as_class: show_as_css_class(ev.show_as.as_deref()),
            time_text,
            tooltip,
        }
    };

    let mut month_cells = Vec::new();
    let mut timed_columns = Vec::new();
    let month_weeks = if mode == CalendarViewMode::Month {
        vis.len() / 7
    } else {
        0
    };

    if mode == CalendarViewMode::Month {
        let max_visible = if month_weeks >= 6 { 3 } else { 4 };
        for d in &vis {
            let mut day_evs: Vec<_> = parsed
                .iter()
                .filter(|(_, ev, s, e)| event_occurs_on_day(ev, s, e, *d, tz))
                .collect();
            day_evs.sort_by(|a, b| {
                b.1.is_all_day
                    .cmp(&a.1.is_all_day)
                    .then_with(|| a.1.start_iso.cmp(&b.1.start_iso))
            });
            let total = day_evs.len();
            let visible_events = day_evs
                .into_iter()
                .take(max_visible)
                .map(|(idx, ev, s, _)| make_pill(*idx, ev, s))
                .collect();
            let overflow_count = total.saturating_sub(max_visible);
            let dow = d.weekday().num_days_from_sunday();
            let day_label = if d.day() == 1 {
                format!("{} 1", MONTH_SHORT[(d.month() - 1) as usize])
            } else {
                d.day().to_string()
            };
            month_cells.push(MonthDayCell {
                date_key: format_date_key(*d),
                day_label,
                other_month: d.month() != anchor.month(),
                is_today: *d == today,
                is_selected: *d == anchor,
                is_weekend: dow == 0 || dow == 6,
                visible_events,
                overflow_count,
            });
        }
    } else {
        for d in &vis {
            let dow = d.weekday().num_days_from_sunday();
            let mut all_day_events = Vec::new();
            let mut timed_raw = Vec::new();
            for &(idx, ev, ref s, ref e) in &parsed {
                if !event_occurs_on_day(ev, s, e, *d, tz) {
                    continue;
                }
                if ev.is_all_day {
                    all_day_events.push(make_pill(idx, ev, s));
                } else {
                    timed_raw.push((idx, ev, s.clone(), e.clone()));
                }
            }
            let timed_events = layout_timed_events(&timed_raw, *d, tz);
            timed_columns.push(TimedDayColumn {
                date_key: format_date_key(*d),
                dow_short: DAY_NAMES_SHORT[dow as usize],
                day_num: d.day(),
                is_today: *d == today,
                is_weekend: dow == 0 || dow == 6,
                all_day_events,
                timed_events,
            });
        }
    }

    CalendarViewModel {
        mode,
        anchor_date: format_date_key(anchor),
        mini_base_month: format_date_key(mini1_first),
        heading,
        fetch_start_iso,
        fetch_end_iso,
        work_start_min,
        work_end_min,
        mini_months,
        month_weeks,
        month_cells,
        timed_columns,
        events_count: events.len(),
    }
}

/// Raw form inputs from the calendar Appointment/Meeting modal.
#[derive(Debug, Clone, Deserialize)]
pub struct CalendarFormInput {
    pub subject: String,
    pub start_date: String,
    pub start_time: String,
    pub end_date: String,
    pub end_time: String,
    pub is_all_day: bool,
    pub location: String,
    pub body_text: String,
    pub attendees_raw: String,
    pub show_as: String,
    pub reminder_value: String,
}

/// Validated & Graph-normalized appointment payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NormalizedCalendarEvent {
    pub subject: String,
    pub start_iso: String,
    pub end_iso: String,
    pub is_all_day: bool,
    pub location: String,
    pub body_text: String,
    pub attendees: Vec<String>,
    pub show_as: String,
    pub is_reminder_on: bool,
    pub reminder_minutes_before_start: u32,
}

/// Validates and normalizes calendar modal form inputs into Graph-compatible ISO timestamps.
pub fn normalize_calendar_form<Tz: TimeZone>(
    form: &CalendarFormInput,
    tz: &Tz,
) -> Result<NormalizedCalendarEvent, String> {
    let subject = form.subject.trim().to_string();
    if subject.is_empty() {
        return Err("Please enter a title for the appointment.".into());
    }

    let (start_iso, end_iso) = if form.is_all_day {
        let sd = parse_date_key(&form.start_date)
            .ok_or_else(|| "Please select a start date.".to_string())?;
        let ed = parse_date_key(&form.end_date).unwrap_or(sd);
        // Graph requires all-day start/end at 00:00:00Z with end = day after inclusive end date
        let s_utc = Utc.from_utc_datetime(&sd.and_hms_opt(0, 0, 0).unwrap());
        let mut e_day = ed + Duration::days(1);
        if e_day <= sd {
            e_day = sd + Duration::days(1);
        }
        let e_utc = Utc.from_utc_datetime(&e_day.and_hms_opt(0, 0, 0).unwrap());
        (s_utc.to_rfc3339(), e_utc.to_rfc3339())
    } else {
        let sd = parse_date_key(&form.start_date)
            .ok_or_else(|| "Please enter valid start and end dates and times.".to_string())?;
        let ed = parse_date_key(if form.end_date.trim().is_empty() {
            &form.start_date
        } else {
            &form.end_date
        })
        .ok_or_else(|| "Please enter valid start and end dates and times.".to_string())?;

        let parse_t = |raw: &str, fallback: (u32, u32)| -> Option<NaiveTime> {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return NaiveTime::from_hms_opt(fallback.0, fallback.1, 0);
            }
            NaiveTime::parse_from_str(trimmed, "%H:%M")
                .or_else(|_| NaiveTime::parse_from_str(trimmed, "%H:%M:%S"))
                .ok()
        };
        let st = parse_t(&form.start_time, (9, 0))
            .ok_or_else(|| "Please enter valid start and end dates and times.".to_string())?;
        let et = parse_t(&form.end_time, (10, 0))
            .ok_or_else(|| "Please enter valid start and end dates and times.".to_string())?;

        let s_local = tz
            .from_local_datetime(&sd.and_time(st))
            .earliest()
            .ok_or_else(|| "Could not resolve local start time.".to_string())?;
        let e_local = tz
            .from_local_datetime(&ed.and_time(et))
            .earliest()
            .ok_or_else(|| "Could not resolve local end time.".to_string())?;

        if e_local <= s_local {
            return Err("End time must be after start time.".into());
        }
        (
            s_local.with_timezone(&Utc).to_rfc3339(),
            e_local.with_timezone(&Utc).to_rfc3339(),
        )
    };

    let attendees: Vec<String> = form
        .attendees_raw
        .split([';', ','])
        .map(str::trim)
        .filter(|s| s.contains('@'))
        .map(str::to_string)
        .collect();

    let rem_val = form.reminder_value.trim();
    let is_reminder_on = !rem_val.eq_ignore_ascii_case("none");
    let reminder_minutes_before_start = if is_reminder_on {
        rem_val.parse::<u32>().unwrap_or(0)
    } else {
        0
    };

    let show_as = if form.show_as.trim().is_empty() {
        "busy".to_string()
    } else {
        form.show_as.trim().to_string()
    };

    Ok(NormalizedCalendarEvent {
        subject,
        start_iso,
        end_iso,
        is_all_day: form.is_all_day,
        location: form.location.trim().to_string(),
        body_text: form.body_text.clone(),
        attendees,
        show_as,
        is_reminder_on,
        reminder_minutes_before_start,
    })
}

/// Maps Graph calendar color names to hex colors for the sidebar list.
pub fn calendar_color_map() -> HashMap<&'static str, &'static str> {
    HashMap::from([
        ("lightBlue", "#0078d4"),
        ("lightGreen", "#107c10"),
        ("lightOrange", "#ca5010"),
        ("lightGray", "#605e5c"),
        ("lightYellow", "#c19c00"),
        ("lightTeal", "#038387"),
        ("lightPink", "#c239b3"),
        ("lightBrown", "#8e562e"),
        ("lightRed", "#d13438"),
        ("auto", "#0078d4"),
    ])
}

/// Today's date key (`"YYYY-MM-DD"`) in the computer's local time zone.
pub fn today_date_key_local() -> String {
    format_date_key(chrono::Local::now().date_naive())
}

/// First day of the month for `date_key` (`"YYYY-MM-01"`), defaulting to today's month.
pub fn month_start_key(date_key: Option<&str>) -> String {
    let d = date_key
        .and_then(parse_date_key)
        .unwrap_or_else(|| chrono::Local::now().date_naive());
    let first = NaiveDate::from_ymd_opt(d.year(), d.month(), 1).unwrap_or(d);
    format_date_key(first)
}

/// Parses an ISO timestamp into its local `"YYYY-MM-DD"` date key.
pub fn iso_to_local_date_key(iso: &str) -> Option<String> {
    let dt = parse_iso_datetime(iso)?.with_timezone(&chrono::Local);
    Some(format_date_key(dt.date_naive()))
}

/// Steps `(anchor_key, mini_base_key)` in local calendar math and returns the new `(anchor_key, mini_base_key)`.
pub fn step_calendar_keys(
    mode: CalendarViewMode,
    anchor_key: Option<&str>,
    mini_base_key: Option<&str>,
    dir: i32,
) -> (String, String) {
    let today = chrono::Local::now().date_naive();
    let anchor = anchor_key.and_then(parse_date_key).unwrap_or(today);
    let mini = mini_base_key
        .and_then(parse_date_key)
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(anchor.year(), anchor.month(), 1).unwrap_or(anchor));
    let (na, nm) = step_calendar_range(mode, anchor, mini, dir);
    (format_date_key(na), format_date_key(nm))
}

/// Shifts a mini-month base key (`"YYYY-MM-01"`) by `delta_months`.
pub fn shift_month_key(mini_base_key: Option<&str>, delta_months: i32) -> String {
    let today = chrono::Local::now().date_naive();
    let base = mini_base_key.and_then(parse_date_key).unwrap_or(today);
    let total = base.year() * 12 + (base.month() as i32 - 1) + delta_months;
    let ny = total.div_euclid(12);
    let nm = (total.rem_euclid(12) + 1) as u32;
    let d = NaiveDate::from_ymd_opt(ny, nm, 1).unwrap_or(base);
    format_date_key(d)
}

/// Computes [`CalendarViewModel`] in the computer's local time zone.
pub fn build_calendar_view_local(
    events: &[CalendarEvent],
    mode: CalendarViewMode,
    anchor_key: Option<&str>,
    mini_base_key: Option<&str>,
    work_start: Option<&str>,
    work_end: Option<&str>,
) -> CalendarViewModel {
    let today = chrono::Local::now().date_naive();
    let anchor = anchor_key.and_then(parse_date_key).unwrap_or(today);
    let mini = mini_base_key
        .and_then(parse_date_key)
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(anchor.year(), anchor.month(), 1).unwrap_or(anchor));
    build_calendar_view(events, mode, anchor, mini, today, work_start, work_end, &chrono::Local)
}

/// Validates and normalizes calendar form inputs in the computer's local time zone.
pub fn normalize_calendar_form_local(
    form: &CalendarFormInput,
) -> Result<NormalizedCalendarEvent, String> {
    normalize_calendar_form(form, &chrono::Local)
}

/// Editor-ready local date/time fields for an existing [`CalendarEvent`].
#[derive(Debug, Clone, Serialize)]
pub struct CalendarEventEditorFields {
    pub start_date: String,
    pub start_time: String,
    pub end_date: String,
    pub end_time: String,
}

/// Converts a [`CalendarEvent`]'s ISO timestamps into local `YYYY-MM-DD` / `HH:MM` editor fields.
pub fn format_event_for_editor_local(ev: &CalendarEvent) -> CalendarEventEditorFields {
    let now = chrono::Local::now();
    let s = parse_iso_datetime(&ev.start_iso)
        .map(|d| d.with_timezone(&chrono::Local))
        .unwrap_or(now);
    let e = parse_iso_datetime(&ev.end_iso)
        .map(|d| d.with_timezone(&chrono::Local))
        .unwrap_or_else(|| s + Duration::minutes(30));
    let display_end_date = if ev.is_all_day && e.date_naive() > s.date_naive() {
        e.date_naive() - Duration::days(1)
    } else {
        e.date_naive()
    };
    CalendarEventEditorFields {
        start_date: format_date_key(s.date_naive()),
        start_time: format!("{:02}:{:02}", s.hour(), s.minute()),
        end_date: format_date_key(display_end_date),
        end_time: format!("{:02}:{:02}", e.hour(), e.minute()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn sample_event(id: &str, subject: &str, start: &str, end: &str, all_day: bool) -> CalendarEvent {
        CalendarEvent {
            account_id: "acct1".into(),
            event_id: id.into(),
            calendar_id: None,
            subject: subject.into(),
            start_iso: start.into(),
            end_iso: end.into(),
            is_all_day: all_day,
            location: None,
            organizer: None,
            attendees: Vec::new(),
            body_preview: None,
            body_text: None,
            show_as: Some("busy".into()),
            is_reminder_on: Some(true),
            reminder_minutes_before_start: Some(15),
        }
    }

    #[test]
    fn visible_days_and_stepping() {
        // Wednesday 2026-12-09
        let wed = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        assert_eq!(visible_days(CalendarViewMode::Day, wed).len(), 1);
        let ww = visible_days(CalendarViewMode::WorkWeek, wed);
        assert_eq!(ww.len(), 5);
        assert_eq!(ww[0], NaiveDate::from_ymd_opt(2026, 12, 7).unwrap()); // Mon
        assert_eq!(ww[4], NaiveDate::from_ymd_opt(2026, 12, 11).unwrap()); // Fri
        let wk = visible_days(CalendarViewMode::Week, wed);
        assert_eq!(wk[0], NaiveDate::from_ymd_opt(2026, 12, 6).unwrap()); // Sun
        assert_eq!(wk[6], NaiveDate::from_ymd_opt(2026, 12, 12).unwrap()); // Sat
        let mo = visible_days(CalendarViewMode::Month, wed);
        assert_eq!(mo.len() % 7, 0);
        assert!(mo.len() == 35 || mo.len() == 42);

        let mini = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let (next_a, next_m) = step_calendar_range(CalendarViewMode::Month, wed, mini, 1);
        assert_eq!(next_a, NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
        assert_eq!(next_m, NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
    }

    #[test]
    fn overlap_clustering_assigns_columns() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        let evs = vec![
            sample_event("1", "A", "2026-12-08T09:00:00Z", "2026-12-08T10:30:00Z", false),
            sample_event("2", "B", "2026-12-08T09:30:00Z", "2026-12-08T11:00:00Z", false),
            sample_event("3", "C", "2026-12-08T10:30:00Z", "2026-12-08T11:30:00Z", false),
            sample_event("4", "Alone", "2026-12-08T14:00:00Z", "2026-12-08T15:00:00Z", false),
        ];
        let view = build_calendar_view(
            &evs,
            CalendarViewMode::Day,
            day,
            NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            day,
            Some("08:00"),
            Some("17:00"),
            &Utc,
        );
        assert_eq!(view.timed_columns.len(), 1);
        let blocks = &view.timed_columns[0].timed_events;
        assert_eq!(blocks.len(), 4);
        // A, B, C form one cluster needing 2 columns (C reuses A's column at 10:30)
        assert_eq!(blocks[0].col, 0);
        assert_eq!(blocks[0].total_cols, 2);
        assert_eq!(blocks[1].col, 1);
        assert_eq!(blocks[1].total_cols, 2);
        assert_eq!(blocks[2].col, 0);
        assert_eq!(blocks[2].total_cols, 2);
        // Alone is a separate cluster of 1 column
        assert_eq!(blocks[3].col, 0);
        assert_eq!(blocks[3].total_cols, 1);
    }

    #[test]
    fn normalize_all_day_and_timed_forms() {
        let tz = FixedOffset::west_opt(8 * 3600).unwrap();
        let all_day = normalize_calendar_form(
            &CalendarFormInput {
                subject: "Holiday".into(),
                start_date: "2026-12-25".into(),
                start_time: "".into(),
                end_date: "2026-12-25".into(),
                end_time: "".into(),
                is_all_day: true,
                location: " Home ".into(),
                body_text: "".into(),
                attendees_raw: "a@x.com; not-an-email, b@y.com".into(),
                show_as: "oof".into(),
                reminder_value: "none".into(),
            },
            &tz,
        )
        .unwrap();
        assert_eq!(all_day.start_iso, "2026-12-25T00:00:00+00:00");
        assert_eq!(all_day.end_iso, "2026-12-26T00:00:00+00:00");
        assert_eq!(all_day.attendees, vec!["a@x.com", "b@y.com"]);
        assert!(!all_day.is_reminder_on);

        let err = normalize_calendar_form(
            &CalendarFormInput {
                subject: "Bad".into(),
                start_date: "2026-12-08".into(),
                start_time: "11:00".into(),
                end_date: "2026-12-08".into(),
                end_time: "10:00".into(),
                is_all_day: false,
                location: "".into(),
                body_text: "".into(),
                attendees_raw: "".into(),
                show_as: "busy".into(),
                reminder_value: "15".into(),
            },
            &tz,
        );
        assert!(err.is_err());
    }
}
