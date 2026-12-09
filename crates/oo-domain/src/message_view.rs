//! Message-list and folder-tree arrangement for the desktop UI (moved here from the JavaScript frontend).
//!
//! * [`arrange_messages`]: filter (All / Unread / Flagged), sort (date, From, Subject, In Folder, size, unread,
//!   flagged; ties broken by date), Outlook date groups ("Today", "Yesterday", "Earlier This Week", ...), the list
//!   date text (`M/D/YYYY h:mm AM`) and the search-result location text (`Store › Folder/Path`).
//! * [`folder_sibling_cmp`]: sibling order in the folder pane (saved drag order, then well-known folders at the top
//!   level, then by name).
//!
//! Text comparisons use the PST search folding from `openpst-text` (case and accents ignored), then plain lowercase,
//! so "Émile" sorts with "emile" the way the old `localeCompare` did.

use std::cmp::Ordering;

use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Timelike};
use serde::{Deserialize, Serialize};

use crate::display::format_bytes;
use crate::models::FolderRole;
use crate::FolderOrderStore;

/// 100 ns intervals between 1601-01-01 and 1970-01-01.
const FILETIME_UNIX_EPOCH: i64 = 116_444_736_000_000_000;

/// One message row as the list knows it. `i` is the caller's index for the row, echoed back in the result.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ListRow {
    pub i: u32,
    /// FILETIME (100 ns since 1601) of delivery; 0 when unknown.
    pub received: f64,
    /// FILETIME of submission; used when `received` is 0.
    pub sent: f64,
    pub sender: String,
    pub subject: String,
    pub size: f64,
    /// Explicit read state (cloud mirrors); when absent the MSGFLAG_READ bit of `flags` decides.
    pub is_read: Option<bool>,
    pub flags: u32,
    /// 2 = flagged (follow up).
    pub flag_status: i64,
    /// Store display name, for the "In Folder" column of search results.
    pub store_name: String,
    pub folder_path: String,
    /// Display To / Cc lines (Field Chooser columns).
    pub to: String,
    pub cc: String,
    /// MAPI importance: 0 low, 1 normal, 2 high.
    pub importance: i32,
    /// Conversation topic.
    pub topic: String,
    pub message_class: String,
}

impl ListRow {
    pub fn timestamp(&self) -> i64 {
        let t = if self.received > 0.0 {
            self.received
        } else {
            self.sent
        };
        if t.is_finite() && t > 0.0 {
            t as i64
        } else {
            0
        }
    }

    pub fn is_unread(&self) -> bool {
        match self.is_read {
            Some(read) => !read,
            None => self.flags & 0x01 == 0,
        }
    }

    pub fn is_flagged(&self) -> bool {
        self.flag_status == 2
    }

    /// "Store › Folder/Path" (root containers stripped), or whichever part exists.
    pub fn location(&self) -> String {
        format_location(&self.store_name, &self.folder_path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortField {
    #[default]
    Date,
    Sender,
    Subject,
    Folder,
    Size,
    Unread,
    Flagged,
    /// Field Chooser columns.
    Sent,
    To,
    Cc,
    Importance,
    Conversation,
    #[serde(rename = "message_class")]
    MessageClass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortDir {
    Asc,
    #[default]
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListFilter {
    #[default]
    All,
    Unread,
    Flagged,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ArrangeOptions {
    pub sort_field: SortField,
    pub sort_dir: SortDir,
    pub filter: ListFilter,
    /// Date groups are only produced when sorting by date.
    pub group_by_date: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArrangedItem {
    pub i: u32,
    pub date_text: String,
    /// The Sent column: submission time, empty when unknown (drafts).
    pub sent_text: String,
    pub location: String,
    pub size_text: String,
}

/// A run of `count` items starting at `start` in [`ArrangedList::items`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DateGroup {
    pub label: &'static str,
    pub start: usize,
    pub count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ArrangedList {
    pub items: Vec<ArrangedItem>,
    /// Empty unless grouping by date.
    pub groups: Vec<DateGroup>,
}

/// Filters, sorts and (optionally) date-groups `rows`, formatting dates in `now`'s time zone.
pub fn arrange_messages<Tz: TimeZone>(
    rows: &[ListRow],
    opts: &ArrangeOptions,
    now: &DateTime<Tz>,
) -> ArrangedList {
    let mut keep: Vec<&ListRow> = rows
        .iter()
        .filter(|r| match opts.filter {
            ListFilter::All => true,
            ListFilter::Unread => r.is_unread(),
            ListFilter::Flagged => r.is_flagged(),
        })
        .collect();

    // Text sort keys are computed once per row, not per comparison.
    let text_key = |r: &ListRow| -> Option<(String, String)> {
        let s = match opts.sort_field {
            SortField::Sender => r.sender.clone(),
            SortField::Subject => r.subject.clone(),
            SortField::Folder => r.location(),
            SortField::To => r.to.clone(),
            SortField::Cc => r.cc.clone(),
            SortField::Conversation => r.topic.clone(),
            SortField::MessageClass => r.message_class.clone(),
            _ => return None,
        };
        Some((openpst_text::fold_str(&s), s.to_lowercase()))
    };
    let mut keyed: Vec<(&ListRow, Option<(String, String)>)> =
        keep.drain(..).map(|r| (r, text_key(r))).collect();

    keyed.sort_by(|(a, ka), (b, kb)| {
        let primary = match opts.sort_field {
            SortField::Date => Ordering::Equal,
            SortField::Sender
            | SortField::Subject
            | SortField::Folder
            | SortField::To
            | SortField::Cc
            | SortField::Conversation
            | SortField::MessageClass => ka.cmp(kb),
            SortField::Sent => a.sent.total_cmp(&b.sent),
            SortField::Importance => a.importance.cmp(&b.importance),
            SortField::Size => a.size.total_cmp(&b.size),
            SortField::Unread => a.is_unread().cmp(&b.is_unread()),
            SortField::Flagged => a.is_flagged().cmp(&b.is_flagged()),
        };
        let ord = primary.then_with(|| a.timestamp().cmp(&b.timestamp()));
        match opts.sort_dir {
            SortDir::Asc => ord,
            SortDir::Desc => ord.reverse(),
        }
    });

    let tz = now.timezone();
    let mut out = ArrangedList::default();
    let bounds = (opts.group_by_date && opts.sort_field == SortField::Date)
        .then(|| GroupBounds::new(&now.date_naive()));
    for (r, _) in keyed {
        let local = filetime_to_datetime(r.timestamp(), &tz);
        if let Some(bounds) = &bounds {
            let label = bounds.label(local.as_ref().map(|d| d.date_naive()));
            match out.groups.last_mut() {
                Some(g) if g.label == label => g.count += 1,
                _ => out.groups.push(DateGroup {
                    label,
                    start: out.items.len(),
                    count: 1,
                }),
            }
        }
        out.items.push(ArrangedItem {
            i: r.i,
            date_text: local.as_ref().map(format_list_date).unwrap_or_default(),
            sent_text: filetime_to_datetime(r.sent as i64, &tz)
                .as_ref()
                .map(format_list_date)
                .unwrap_or_default(),
            location: r.location(),
            size_text: format_bytes(if r.size.is_finite() && r.size > 0.0 {
                r.size as u64
            } else {
                0
            }),
        });
    }
    out
}

/// [`arrange_messages`] in the computer's local time zone, as of now.
pub fn arrange_messages_local(rows: &[ListRow], opts: &ArrangeOptions) -> ArrangedList {
    arrange_messages(rows, opts, &chrono::Local::now())
}

/// FILETIME -> date-time in `tz`; `None` for 0 / before 1970 / out of range.
pub fn filetime_to_datetime<Tz: TimeZone>(ft: i64, tz: &Tz) -> Option<DateTime<Tz>> {
    if ft <= 0 {
        return None;
    }
    let ms = ft / 10_000 - FILETIME_UNIX_EPOCH / 10_000;
    if ms <= 0 {
        return None;
    }
    tz.timestamp_millis_opt(ms).single()
}

/// `M/D/YYYY h:mm AM` (Outlook's list format).
pub fn format_list_date<Tz: TimeZone>(d: &DateTime<Tz>) -> String {
    let (pm, hour) = d.hour12();
    format!(
        "{}/{}/{} {}:{:02} {}",
        d.month(),
        d.day(),
        d.year(),
        hour,
        d.minute(),
        if pm { "PM" } else { "AM" }
    )
}

/// The "In Folder" text of a search hit: store name and folder path without the PST root container.
pub fn format_location(store_name: &str, folder_path: &str) -> String {
    const ROOTS: [&str; 4] = [
        "top of outlook data file/",
        "top of personal folders/",
        "ipm_subtree/",
        "top of information store/",
    ];
    let mut path = folder_path.trim().trim_start_matches('/');
    let lower = path.to_lowercase();
    if let Some(root) = ROOTS.iter().find(|r| lower.starts_with(*r)) {
        // The root names are ASCII, so the byte length is the same in `path`.
        path = &path[root.len()..];
    }
    match (store_name.is_empty(), path.is_empty()) {
        (false, false) => format!("{store_name} \u{203a} {path}"),
        (false, true) => store_name.to_string(),
        _ => path.to_string(),
    }
}

/// Start dates of Outlook's date groups for "today" (weeks start on Sunday).
struct GroupBounds {
    today: NaiveDate,
    yesterday: NaiveDate,
    week: NaiveDate,
    last_week: NaiveDate,
    month: NaiveDate,
    last_month: NaiveDate,
}

impl GroupBounds {
    fn new(today: &NaiveDate) -> Self {
        let today = *today;
        let week = today - Duration::days(i64::from(today.weekday().num_days_from_sunday()));
        let month = today.with_day(1).unwrap_or(today);
        let last_month = (month - Duration::days(1)).with_day(1).unwrap_or(month);
        GroupBounds {
            today,
            yesterday: today - Duration::days(1),
            week,
            last_week: week - Duration::days(7),
            month,
            last_month,
        }
    }

    fn label(&self, day: Option<NaiveDate>) -> &'static str {
        let Some(d) = day else { return "Older" };
        if d >= self.today {
            "Today"
        } else if d >= self.yesterday {
            "Yesterday"
        } else if d >= self.week {
            "Earlier This Week"
        } else if d >= self.last_week {
            "Last Week"
        } else if d >= self.month {
            "Earlier This Month"
        } else if d >= self.last_month {
            "Last Month"
        } else {
            "Older"
        }
    }
}

/// Well-known folders, in the order they appear at the top of a store.
pub const WELL_KNOWN_FOLDER_ORDER: [&str; 12] = [
    "inbox",
    "starred",
    "important",
    "sent",
    "sent items",
    "drafts",
    "spam",
    "junk email",
    "trash",
    "deleted items",
    "outbox",
    "archive",
];

fn well_known_rank(name: &str) -> usize {
    let lower = name.to_lowercase();
    WELL_KNOWN_FOLDER_ORDER
        .iter()
        .position(|w| *w == lower)
        .unwrap_or(WELL_KNOWN_FOLDER_ORDER.len())
}

/// Order of two sibling folders under `parent_key` (`"<store_id>|<parent_nid>"`): the user's saved drag order
/// first, then (top level only) well-known folders, then by name.
pub fn folder_sibling_cmp(
    orders: &FolderOrderStore,
    parent_key: &str,
    top_level: bool,
    a: (u32, &str),
    b: (u32, &str),
) -> Ordering {
    orders
        .rank_of(parent_key, &a.0.to_string())
        .cmp(&orders.rank_of(parent_key, &b.0.to_string()))
        .then_with(|| {
            if top_level {
                well_known_rank(a.1).cmp(&well_known_rank(b.1))
            } else {
                Ordering::Equal
            }
        })
        .then_with(|| {
            (openpst_text::fold_str(a.1), a.1.to_lowercase())
                .cmp(&(openpst_text::fold_str(b.1), b.1.to_lowercase()))
        })
}

/// Returns `"inbox"` or `"junk"` when `folder_name` participates in automatic spam checking.
pub fn junk_folder_role(folder_name: &str) -> Option<&'static str> {
    match FolderRole::infer_from_name(folder_name) {
        FolderRole::Inbox => Some("inbox"),
        FolderRole::JunkEmail => Some("junk"),
        _ => None,
    }
}

/// Computes the neighboring `(store_id, msg_nid)` to open after removing `removed_nids`
/// from `store_id`, preserving Outlook's "move to next item, or previous if at bottom" behavior.
pub fn compute_neighbor_after_removal(
    ordered_rows: &[(String, u32)],
    active: Option<(&str, u32)>,
    removed_store_id: &str,
    removed_nids: &[u32],
) -> Option<(String, u32)> {
    let removed: std::collections::HashSet<u32> = removed_nids.iter().copied().collect();
    let anchor_idx = active
        .and_then(|(a_sid, a_nid)| {
            ordered_rows
                .iter()
                .position(|(sid, nid)| *nid == a_nid && sid == a_sid)
        })
        .or_else(|| {
            ordered_rows
                .iter()
                .position(|(sid, nid)| removed.contains(nid) && sid == removed_store_id)
        })?;

    for (sid, nid) in &ordered_rows[anchor_idx + 1..] {
        if !removed.contains(nid) || sid != removed_store_id {
            return Some((sid.clone(), *nid));
        }
    }
    for (sid, nid) in ordered_rows[..anchor_idx].iter().rev() {
        if !removed.contains(nid) || sid != removed_store_id {
            return Some((sid.clone(), *nid));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, Utc};

    fn ft(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> f64 {
        let ms = Utc
            .with_ymd_and_hms(y, mo, d, h, mi, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        ((ms + FILETIME_UNIX_EPOCH / 10_000) * 10_000) as f64
    }

    fn row(i: u32, received: f64, sender: &str, subject: &str) -> ListRow {
        ListRow {
            i,
            received,
            sender: sender.into(),
            subject: subject.into(),
            flags: 1,
            ..Default::default()
        }
    }

    fn order(list: &ArrangedList) -> Vec<u32> {
        list.items.iter().map(|it| it.i).collect()
    }

    // Wednesday 2026-12-16 10:00 UTC
    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 16, 10, 0, 0)
            .single()
            .unwrap()
    }

    #[test]
    fn list_date_format() {
        let d = Utc.with_ymd_and_hms(2026, 3, 5, 0, 7, 0).single().unwrap();
        assert_eq!(format_list_date(&d), "3/5/2026 12:07 AM");
        let d = Utc
            .with_ymd_and_hms(2026, 12, 25, 15, 30, 0)
            .single()
            .unwrap();
        assert_eq!(format_list_date(&d), "12/25/2026 3:30 PM");
        let x = ListRow {
            received: ft(2026, 12, 25, 15, 30),
            ..Default::default()
        };
        let tz = FixedOffset::west_opt(5 * 3600).unwrap();
        let local = filetime_to_datetime(x.timestamp(), &tz).unwrap();
        assert_eq!(format_list_date(&local), "12/25/2026 10:30 AM");
        assert!(filetime_to_datetime(0, &Utc).is_none());
    }

    #[test]
    fn sorts_by_date_with_sent_fallback() {
        let mut only_sent = row(3, 0.0, "c", "c");
        only_sent.sent = ft(2026, 12, 10, 9, 0);
        let rows = vec![
            row(1, ft(2026, 12, 1, 9, 0), "a", "a"),
            row(2, ft(2026, 12, 15, 9, 0), "b", "b"),
            only_sent,
        ];
        let desc = arrange_messages(&rows, &ArrangeOptions::default(), &now());
        assert_eq!(order(&desc), [2, 3, 1]);
        let asc = arrange_messages(
            &rows,
            &ArrangeOptions {
                sort_dir: SortDir::Asc,
                ..Default::default()
            },
            &now(),
        );
        assert_eq!(order(&asc), [1, 3, 2]);
    }

    #[test]
    fn text_sort_ignores_case_and_accents_then_date() {
        let rows = vec![
            row(1, ft(2026, 12, 1, 9, 0), "zoe", ""),
            row(2, ft(2026, 12, 2, 9, 0), "Émile", ""),
            row(3, ft(2026, 12, 3, 9, 0), "emile", ""),
            row(4, ft(2026, 12, 4, 9, 0), "Adam", ""),
        ];
        let opts = ArrangeOptions {
            sort_field: SortField::Sender,
            sort_dir: SortDir::Asc,
            ..Default::default()
        };
        // "Émile" and "emile" fold equal and lowercase differently ("é" > "e"); date only breaks full ties.
        assert_eq!(order(&arrange_messages(&rows, &opts, &now())), [4, 3, 2, 1]);
    }

    #[test]
    fn filters_unread_and_flagged() {
        let mut unread = row(1, ft(2026, 12, 1, 9, 0), "a", "a");
        unread.flags = 0;
        let mut read_cloud = row(2, ft(2026, 12, 2, 9, 0), "b", "b");
        read_cloud.flags = 0;
        read_cloud.is_read = Some(true);
        let mut flagged = row(3, ft(2026, 12, 3, 9, 0), "c", "c");
        flagged.flag_status = 2;
        let rows = vec![unread, read_cloud, flagged];
        let unread_only = ArrangeOptions {
            filter: ListFilter::Unread,
            ..Default::default()
        };
        assert_eq!(order(&arrange_messages(&rows, &unread_only, &now())), [1]);
        let flagged_only = ArrangeOptions {
            filter: ListFilter::Flagged,
            ..Default::default()
        };
        assert_eq!(order(&arrange_messages(&rows, &flagged_only, &now())), [3]);
        let by_unread = ArrangeOptions {
            sort_field: SortField::Unread,
            ..Default::default()
        };
        assert_eq!(
            order(&arrange_messages(&rows, &by_unread, &now())),
            [1, 3, 2]
        );
    }

    #[test]
    fn date_groups() {
        let rows = vec![
            row(1, ft(2026, 12, 16, 8, 0), "", ""), // Today (Wed)
            row(2, ft(2026, 12, 15, 8, 0), "", ""), // Yesterday
            row(3, ft(2026, 12, 13, 8, 0), "", ""), // Sunday: Earlier This Week
            row(4, ft(2026, 12, 7, 8, 0), "", ""),  // Last Week
            row(5, ft(2026, 12, 2, 8, 0), "", ""),  // Earlier This Month
            row(6, ft(2026, 11, 20, 8, 0), "", ""), // Last Month
            row(7, ft(2025, 1, 1, 8, 0), "", ""),   // Older
            row(8, 0.0, "", ""),                    // no date: Older
        ];
        let opts = ArrangeOptions {
            group_by_date: true,
            ..Default::default()
        };
        let list = arrange_messages(&rows, &opts, &now());
        let labels: Vec<(&str, usize, usize)> = list
            .groups
            .iter()
            .map(|g| (g.label, g.start, g.count))
            .collect();
        assert_eq!(
            labels,
            [
                ("Today", 0, 1),
                ("Yesterday", 1, 1),
                ("Earlier This Week", 2, 1),
                ("Last Week", 3, 1),
                ("Earlier This Month", 4, 1),
                ("Last Month", 5, 1),
                ("Older", 6, 2),
            ]
        );
        assert_eq!(list.items[7].date_text, "");
        // No groups unless sorting by date.
        let by_size = ArrangeOptions {
            group_by_date: true,
            sort_field: SortField::Size,
            ..Default::default()
        };
        assert!(arrange_messages(&rows, &by_size, &now()).groups.is_empty());
    }

    #[test]
    fn january_last_month_is_december() {
        let jan = Utc
            .with_ymd_and_hms(2027, 1, 20, 10, 0, 0)
            .single()
            .unwrap();
        let rows = vec![row(1, ft(2026, 12, 5, 8, 0), "", "")];
        let opts = ArrangeOptions {
            group_by_date: true,
            ..Default::default()
        };
        assert_eq!(
            arrange_messages(&rows, &opts, &jan).groups[0].label,
            "Last Month"
        );
    }

    #[test]
    fn location_text() {
        assert_eq!(
            format_location("me@x.com", "/Top of Outlook data file/Inbox/Bills"),
            "me@x.com \u{203a} Inbox/Bills"
        );
        assert_eq!(
            format_location("Archive", "IPM_SUBTREE/Sent Items"),
            "Archive \u{203a} Sent Items"
        );
        assert_eq!(format_location("Archive", ""), "Archive");
        assert_eq!(format_location("", "Inbox"), "Inbox");
    }

    #[test]
    fn folder_order_saved_then_well_known_then_name() {
        let mut orders = FolderOrderStore::default();
        let mut names = [
            (10, "Zeta"),
            (11, "Inbox"),
            (12, "alpha"),
            (13, "Sent Items"),
            (14, "Beta"),
        ];
        names.sort_by(|a, b| folder_sibling_cmp(&orders, "s|1", true, *a, *b));
        assert_eq!(
            names.iter().map(|n| n.1).collect::<Vec<_>>(),
            ["Inbox", "Sent Items", "alpha", "Beta", "Zeta"]
        );
        // Below the top level, well-known names are not special.
        names.sort_by(|a, b| folder_sibling_cmp(&orders, "s|99", false, *a, *b));
        assert_eq!(
            names.iter().map(|n| n.1).collect::<Vec<_>>(),
            ["alpha", "Beta", "Inbox", "Sent Items", "Zeta"]
        );
        orders.set_order("s|1", vec!["14".into(), "10".into()]);
        names.sort_by(|a, b| folder_sibling_cmp(&orders, "s|1", true, *a, *b));
        assert_eq!(
            names.iter().map(|n| n.1).collect::<Vec<_>>(),
            ["Beta", "Zeta", "Inbox", "Sent Items", "alpha"]
        );
    }

    #[test]
    fn field_chooser_sorts_and_sent_text() {
        let mut a = row(1, ft(2026, 12, 15, 9, 0), "a", "a");
        a.to = "Zed".into();
        a.importance = 2;
        a.sent = ft(2026, 12, 15, 8, 0);
        let mut b = row(2, ft(2026, 12, 14, 9, 0), "b", "b");
        b.to = "amy".into();
        b.importance = 0;
        b.sent = ft(2026, 12, 14, 8, 30);
        let rows = vec![a, b];
        let by = |f: SortField, d: SortDir| ArrangeOptions { sort_field: f, sort_dir: d, ..Default::default() };
        assert_eq!(order(&arrange_messages(&rows, &by(SortField::To, SortDir::Asc), &now())), [2, 1]);
        assert_eq!(order(&arrange_messages(&rows, &by(SortField::Importance, SortDir::Desc), &now())), [1, 2]);
        assert_eq!(order(&arrange_messages(&rows, &by(SortField::Sent, SortDir::Asc), &now())), [2, 1]);
        let out = arrange_messages(&rows, &by(SortField::Sent, SortDir::Desc), &now());
        assert_eq!(out.items[0].sent_text, "12/15/2026 8:00 AM");
        let none = arrange_messages(&[row(3, ft(2026, 12, 1, 9, 0), "c", "c")], &ArrangeOptions::default(), &now());
        assert_eq!(none.items[0].sent_text, "", "no sent time -> empty");
        let f: SortField = serde_json::from_str("\"message_class\"").unwrap();
        assert_eq!(f, SortField::MessageClass);
    }
}