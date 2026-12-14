//! Shared display & formatting helpers for the desktop UI (moved from JavaScript).
//!
//! Centralizes byte sizes, sender/contact initials and avatar colors, reader dates,
//! and reminder duration/range strings so all windows (main, reader, compose,
//! calendar, people, reminders) format values identically.

use chrono::{DateTime, Datelike, FixedOffset, NaiveDateTime, TimeZone, Timelike, Utc};

const AVATAR_PALETTE: [&str; 10] = [
    "#0078d4", "#107c10", "#8764b8", "#c239b3", "#ca5010",
    "#038387", "#498205", "#986f0b", "#d13438", "#005a9e",
];

const WEEKDAY_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTH_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Formats a byte count for message list & attachment chips (`""` for 0).
pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    if bytes < 1024 * 1024 {
        let kb = ((bytes as f64) / 1024.0).round() as u64;
        return format!("{kb} KB");
    }
    if bytes < 1024 * 1024 * 1024 {
        let mb = (bytes as f64) / (1024.0 * 1024.0);
        if mb >= 100.0 {
            return format!("{} MB", mb.round() as u64);
        }
        return format!("{mb:.1} MB");
    }
    let gb = (bytes as f64) / (1024.0 * 1024.0 * 1024.0);
    format!("{gb:.1} GB")
}

/// Formats a byte count for compose attachment chips (always non-empty, 1–2 decimals).
pub fn format_bytes_exact(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    if bytes < 1024 * 1024 {
        return format!("{:.1} KB", (bytes as f64) / 1024.0);
    }
    format!("{:.2} MB", (bytes as f64) / (1024.0 * 1024.0))
}

/// Deterministic Outlook-style avatar background hex color from an email or name seed.
pub fn avatar_color(seed: &str) -> &'static str {
    let mut h: u32 = 0;
    let s = if seed.trim().is_empty() { "?" } else { seed.trim() };
    for ch in s.chars().flat_map(char::to_lowercase) {
        h = h.wrapping_mul(31).wrapping_add(ch as u32);
    }
    AVATAR_PALETTE[(h as usize) % AVATAR_PALETTE.len()]
}

/// Outlook-style 1–2 character avatar initials from a display name and/or email address.
pub fn avatar_initials(name: &str, email: &str) -> String {
    let cleaned_name = name
        .replace([',', '"', '<', '>'], " ")
        .trim()
        .to_string();
    let words: Vec<&str> = cleaned_name
        .split_whitespace()
        .map(|w| w.trim_matches(|c| matches!(c, '\'' | '"' | '(' | ')' | '<' | '>')))
        .filter(|w| w.chars().next().is_some_and(char::is_alphanumeric))
        .collect();
    if words.len() >= 2 {
        let a = words[0]
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        let b = words[words.len() - 1]
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        return format!("{a}{b}");
    }
    if let Some(w) = words.first() {
        let two: String = w.chars().take(2).flat_map(char::to_uppercase).collect();
        if !two.is_empty() {
            return two;
        }
    }
    let fallback: String = email
        .trim()
        .trim_matches(|c| matches!(c, '"' | '<' | '>'))
        .chars()
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    if fallback.is_empty() {
        "?".to_string()
    } else {
        fallback
    }
}

/// Formats `"Name <email>"` when both exist and differ, otherwise whichever is non-empty.
pub fn format_from_display(name: &str, email: &str) -> String {
    let n = name.trim();
    let e = email.trim();
    match (n.is_empty(), e.is_empty()) {
        (false, false) if !n.eq_ignore_ascii_case(e) => format!("{n} <{e}>"),
        (false, _) => n.to_string(),
        (true, false) => e.to_string(),
        (true, true) => "(Unknown)".to_string(),
    }
}

/// Parses an ISO-8601 / RFC-3339 timestamp, normalizing bare Graph timestamps (without TZ) to UTC.
pub fn parse_iso_datetime(iso: &str) -> Option<DateTime<FixedOffset>> {
    let trimmed = iso.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt);
    }
    // Try common RFC-3339 without seconds or space separator
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return Some(Utc.from_utc_datetime(&naive).fixed_offset());
        }
    }
    None
}

/// Formats a 24-hour `(hour, minute)` as Outlook compact time (`"9 AM"` or `"9:30 AM"`).
pub fn format_short_time(hour: u32, minute: u32) -> String {
    let suffix = if hour >= 12 { "PM" } else { "AM" };
    let h12 = match hour % 12 {
        0 => 12,
        h => h,
    };
    if minute == 0 {
        format!("{h12} {suffix}")
    } else {
        format!("{h12}:{minute:02} {suffix}")
    }
}

/// Formats an ISO date for the reading pane header (`"Mon 12/8/2026 2:19 AM"`).
pub fn format_reader_date<Tz: TimeZone>(iso: &str, tz: &Tz) -> String {
    let Some(parsed) = parse_iso_datetime(iso) else {
        return iso.trim().to_string();
    };
    let local = parsed.with_timezone(tz);
    let wd = WEEKDAY_SHORT[local.weekday().num_days_from_sunday() as usize];
    let (pm, hr) = local.hour12();
    format!(
        "{wd} {}/{}/{} {}:{:02} {}",
        local.month(),
        local.day(),
        local.year(),
        hr,
        local.minute(),
        if pm { "PM" } else { "AM" }
    )
}

/// Formats an ISO date for the reading pane header in the computer's local time zone.
pub fn format_reader_date_local(iso: Option<&str>) -> String {
    let Some(s) = iso.filter(|s| !s.trim().is_empty()) else {
        return String::new();
    };
    format_reader_date(s, &chrono::Local)
}

/// Formats a reminder due-in string (e.g. `"Now"`, `"15 minutes overdue"`, `"In 2 hours"`)
/// and returns `(label, is_overdue)`.
pub fn format_reminder_due_in(event_start_unix: i64, now_unix: i64) -> (String, bool) {
    let diff_sec = event_start_unix - now_unix;
    let is_overdue = diff_sec < 0;
    let abs_min = ((diff_sec.abs() as f64) / 60.0).round() as i64;
    if abs_min < 1 {
        return ("Now".to_string(), is_overdue);
    }
    let dur = if abs_min < 60 {
        format!("{abs_min} minute{}", if abs_min == 1 { "" } else { "s" })
    } else {
        let hrs = ((abs_min as f64) / 60.0).round() as i64;
        if hrs < 48 {
            format!("{hrs} hour{}", if hrs == 1 { "" } else { "s" })
        } else {
            let days = ((hrs as f64) / 24.0).round() as i64;
            if days < 14 {
                format!("{days} day{}", if days == 1 { "" } else { "s" })
            } else {
                let wks = ((days as f64) / 7.0).round() as i64;
                format!("{wks} week{}", if wks == 1 { "" } else { "s" })
            }
        }
    };
    if is_overdue {
        (format!("{dur} overdue"), true)
    } else {
        (format!("In {dur}"), false)
    }
}

/// Formats a reminder start/end range (e.g. `"Mon, Dec 8, 2026  9:00 AM – 10:00 AM"`).
pub fn format_reminder_range<Tz: TimeZone>(start_iso: &str, end_iso: &str, tz: &Tz) -> String {
    let Some(s_dt) = parse_iso_datetime(start_iso) else {
        return start_iso.trim().to_string();
    };
    let s = s_dt.with_timezone(tz);
    let wd = WEEKDAY_SHORT[s.weekday().num_days_from_sunday() as usize];
    let mo = MONTH_SHORT[(s.month() - 1) as usize];
    let (s_pm, s_hr) = s.hour12();
    let start_time = format!("{s_hr}:{:02} {}", s.minute(), if s_pm { "PM" } else { "AM" });
    let date_part = format!("{wd}, {mo} {}, {}", s.day(), s.year());
    if let Some(e_dt) = parse_iso_datetime(end_iso) {
        let e = e_dt.with_timezone(tz);
        let (e_pm, e_hr) = e.hour12();
        let end_time = format!("{e_hr}:{:02} {}", e.minute(), if e_pm { "PM" } else { "AM" });
        format!("{date_part}  {start_time} \u{2013} {end_time}")
    } else {
        format!("{date_part}  {start_time}")
    }
}

/// Formats a reminder start/end range in the local time zone.
pub fn format_reminder_range_local(start_iso: &str, end_iso: &str) -> String {
    format_reminder_range(start_iso, end_iso, &chrono::Local)
}

/// Formats a reminder due-in string relative to the current wall clock.
pub fn format_reminder_due_in_now(event_start_unix: i64) -> (String, bool) {
    let now = Utc::now().timestamp();
    format_reminder_due_in(event_start_unix, now)
}

/// Formats the current local wall-clock time as `"YYYY-MM-DD HH:MM:SS"` for persistent log lines.
pub fn format_local_log_timestamp() -> String {
    let now = chrono::Local::now();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.year(),
        now.month(),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn bytes_formatting() {
        assert_eq!(format_bytes(0), "");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024 + 512 * 1024), "3.5 MB");
        assert_eq!(format_bytes(120 * 1024 * 1024), "120 MB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.0 GB");
        assert_eq!(format_bytes_exact(0), "0 B");
        assert_eq!(format_bytes_exact(1536), "1.5 KB");
        assert_eq!(format_bytes_exact(2 * 1024 * 1024), "2.00 MB");
    }

    #[test]
    fn initials_and_colors() {
        assert_eq!(avatar_initials("Petri, Bryan", "b@x.com"), "PB");
        assert_eq!(avatar_initials("Alice Johnson", "a@x.com"), "AJ");
        assert_eq!(avatar_initials("Madonna", ""), "MA");
        assert_eq!(avatar_initials("", "ops@example.com"), "OP");
        assert_eq!(avatar_initials("", ""), "?");
        assert_eq!(avatar_color("Alice@Example.com"), avatar_color("alice@example.com"));
        assert!(avatar_color("test@example.com").starts_with('#'));
    }

    #[test]
    fn from_display_formatting() {
        assert_eq!(
            format_from_display("Alice", "alice@example.com"),
            "Alice <alice@example.com>"
        );
        assert_eq!(
            format_from_display("alice@example.com", "ALICE@example.com"),
            "alice@example.com"
        );
        assert_eq!(format_from_display("", "a@b.com"), "a@b.com");
        assert_eq!(format_from_display("", ""), "(Unknown)");
    }

    #[test]
    fn reader_date_and_bare_graph_iso() {
        let tz = FixedOffset::west_opt(8 * 3600).unwrap();
        assert_eq!(
            format_reader_date("2026-12-08T17:30:00Z", &tz),
            "Tue 12/8/2026 9:30 AM"
        );
        // Bare Graph ISO without Z treated as UTC
        assert_eq!(
            format_reader_date("2026-12-08T17:30:00.0000000", &tz),
            "Tue 12/8/2026 9:30 AM"
        );
    }

    #[test]
    fn reminder_due_in_and_range() {
        assert_eq!(format_reminder_due_in(1000, 1000), ("Now".into(), false));
        assert_eq!(
            format_reminder_due_in(1000, 1000 + 900),
            ("15 minutes overdue".into(), true)
        );
        assert_eq!(
            format_reminder_due_in(1000 + 7200, 1000),
            ("In 2 hours".into(), false)
        );
        assert_eq!(
            format_reminder_due_in(1000 + 3 * 86400, 1000),
            ("In 3 days".into(), false)
        );
        assert_eq!(
            format_reminder_due_in(1000 - 21 * 86400, 1000),
            ("3 weeks overdue".into(), true)
        );

        let tz = FixedOffset::west_opt(5 * 3600).unwrap();
        assert_eq!(
            format_reminder_range("2026-12-08T14:00:00Z", "2026-12-08T15:30:00Z", &tz),
            "Tue, Dec 8, 2026  9:00 AM \u{2013} 10:30 AM"
        );
    }
}
