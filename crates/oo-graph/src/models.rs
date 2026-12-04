use oo_domain::{
    CalendarEvent, CalendarSummary, ContactFolderSummary, ContactItem, EmailAddress, FlagStatus,
    FolderRole, ReminderItem,
};
use oo_mirror::{RemoteMirrorMessage, RemoteMirrorRecipient};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// MAPI `PR_MESSAGE_SIZE` extended property identifier in Microsoft Graph.
pub const PR_MESSAGE_SIZE_EXT_PROP: &str = "Integer 0x0E08";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphMailFolder {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub parent_folder_id: Option<String>,
    #[serde(default)]
    pub child_folder_count: u32,
    #[serde(default)]
    pub unread_item_count: u32,
    #[serde(default)]
    pub total_item_count: u32,
}

impl GraphMailFolder {
    pub fn inferred_role(&self) -> FolderRole {
        FolderRole::infer_from_name(&self.display_name)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphEmailAddress {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphRecipient {
    pub email_address: GraphEmailAddress,
}

impl GraphRecipient {
    pub fn into_domain(self) -> EmailAddress {
        EmailAddress::new(
            self.email_address.name.unwrap_or_default(),
            self.email_address.address.unwrap_or_default(),
        )
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphItemBody {
    #[serde(default)]
    pub content_type: String,
    #[serde(default)]
    pub content: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphInternetHeader {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphFollowupFlag {
    #[serde(default)]
    pub flag_status: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GraphSingleValueExtProp {
    pub id: String,
    pub value: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphMessage {
    pub id: String,
    #[serde(rename = "@odata.etag", default)]
    pub etag: Option<String>,
    #[serde(rename = "@removed", default)]
    pub removed: Option<Value>,
    #[serde(default)]
    pub parent_folder_id: Option<String>,
    #[serde(default)]
    pub internet_message_id: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub from: Option<GraphRecipient>,
    #[serde(default)]
    pub to_recipients: Vec<GraphRecipient>,
    #[serde(default)]
    pub cc_recipients: Vec<GraphRecipient>,
    #[serde(default)]
    pub bcc_recipients: Vec<GraphRecipient>,
    #[serde(default)]
    pub sent_date_time: Option<String>,
    #[serde(default)]
    pub received_date_time: Option<String>,
    #[serde(default)]
    pub importance: Option<String>,
    #[serde(default)]
    pub is_read: Option<bool>,
    #[serde(default)]
    pub has_attachments: Option<bool>,
    #[serde(default)]
    pub flag: Option<GraphFollowupFlag>,
    #[serde(default)]
    pub body: Option<GraphItemBody>,
    #[serde(default)]
    pub body_preview: Option<String>,
    #[serde(default)]
    pub internet_message_headers: Vec<GraphInternetHeader>,
    #[serde(default)]
    pub single_value_extended_properties: Vec<GraphSingleValueExtProp>,
}

impl GraphMessage {
    pub fn is_removed(&self) -> bool {
        self.removed.is_some()
    }

    /// Extracts `PR_MESSAGE_SIZE` (`Integer 0x0E08`) if present in extended properties.
    pub fn pr_message_size(&self) -> i64 {
        for prop in &self.single_value_extended_properties {
            if prop.id.eq_ignore_ascii_case(PR_MESSAGE_SIZE_EXT_PROP)
                || prop.id.to_ascii_lowercase().ends_with("0x0e08")
            {
                if let Ok(sz) = prop.value.trim().parse::<i64>() {
                    return sz.max(0);
                }
            }
        }
        0
    }

    pub fn parsed_flag_status(&self) -> FlagStatus {
        match self
            .flag
            .as_ref()
            .map(|f| f.flag_status.to_ascii_lowercase())
            .as_deref()
        {
            Some("flagged") => FlagStatus::Flagged,
            Some("complete") => FlagStatus::Complete,
            _ => FlagStatus::None,
        }
    }

    pub fn parsed_importance(&self) -> i32 {
        match self
            .importance
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("low") => 0,
            Some("high") => 2,
            _ => 1,
        }
    }

    pub fn formatted_transport_headers(&self) -> Option<String> {
        if self.internet_message_headers.is_empty() {
            return None;
        }
        let mut out = String::new();
        for h in &self.internet_message_headers {
            out.push_str(&h.name);
            out.push_str(": ");
            out.push_str(&h.value);
            out.push_str("\r\n");
        }
        Some(out)
    }

    /// Converts a Graph message into `oo-mirror`'s provider-neutral [`RemoteMirrorMessage`].
    pub fn to_mirror_message(&self) -> RemoteMirrorMessage {
        let (sender_name, sender_email) = match &self.from {
            Some(r) => (
                r.email_address.name.clone().unwrap_or_default(),
                r.email_address.address.clone().unwrap_or_default(),
            ),
            None => (String::new(), String::new()),
        };

        let mut recipients = Vec::new();
        for r in &self.to_recipients {
            recipients.push(RemoteMirrorRecipient {
                name: r.email_address.name.clone().unwrap_or_default(),
                email: r.email_address.address.clone().unwrap_or_default(),
                kind: 1,
            });
        }
        for r in &self.cc_recipients {
            recipients.push(RemoteMirrorRecipient {
                name: r.email_address.name.clone().unwrap_or_default(),
                email: r.email_address.address.clone().unwrap_or_default(),
                kind: 2,
            });
        }
        for r in &self.bcc_recipients {
            recipients.push(RemoteMirrorRecipient {
                name: r.email_address.name.clone().unwrap_or_default(),
                email: r.email_address.address.clone().unwrap_or_default(),
                kind: 3,
            });
        }

        let (body_html, body_text) = match &self.body {
            Some(b) if b.content_type.eq_ignore_ascii_case("html") => {
                (Some(b.content.clone()), self.body_preview.clone())
            }
            Some(b) => (None, Some(b.content.clone())),
            None => (None, self.body_preview.clone()),
        };

        RemoteMirrorMessage {
            remote_id: self.id.clone(),
            internet_message_id: self.internet_message_id.clone(),
            etag: self.etag.clone(),
            subject: self.subject.clone().unwrap_or_default(),
            sender_name,
            sender_email,
            body_text,
            body_html,
            transport_headers: self.formatted_transport_headers(),
            sent_unix: self
                .sent_date_time
                .as_deref()
                .and_then(parse_iso8601_unix)
                .unwrap_or(0),
            received_unix: self
                .received_date_time
                .as_deref()
                .and_then(parse_iso8601_unix)
                .unwrap_or(0),
            importance: self.parsed_importance(),
            is_read: self.is_read.unwrap_or(false),
            flag_status: self.parsed_flag_status(),
            size_bytes: self.pr_message_size(),
            recipients,
            attachments: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphAttachment {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub content_id: Option<String>,
    #[serde(default)]
    pub size: usize,
    #[serde(default)]
    pub is_inline: bool,
    #[serde(default)]
    pub content_bytes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct GraphDeltaPage {
    pub messages: Vec<GraphMessage>,
    pub removed_ids: Vec<String>,
    pub next_link: Option<String>,
    pub delta_link: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GraphBatchRequestItem {
    pub id: String,
    pub method: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<serde_json::Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GraphBatchResponseItem {
    pub id: String,
    pub status: u16,
    #[serde(default)]
    pub body: Value,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphDateTimeZone {
    #[serde(default)]
    pub date_time: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphLocation {
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphAttendee {
    pub email_address: GraphEmailAddress,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphCalendar {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub can_edit: Option<bool>,
    #[serde(default)]
    pub is_default_calendar: Option<bool>,
}

impl GraphCalendar {
    pub fn into_domain(self, account_id: &str) -> CalendarSummary {
        CalendarSummary {
            account_id: account_id.to_string(),
            calendar_id: self.id,
            name: if self.name.trim().is_empty() {
                "Calendar".into()
            } else {
                self.name
            },
            color: self.color.unwrap_or_else(|| "auto".into()),
            can_edit: self.can_edit.unwrap_or(true),
            is_default: self.is_default_calendar.unwrap_or(false),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphCalendarEvent {
    pub id: String,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub start: Option<GraphDateTimeZone>,
    #[serde(default)]
    pub end: Option<GraphDateTimeZone>,
    #[serde(default)]
    pub is_all_day: bool,
    #[serde(default)]
    pub location: Option<GraphLocation>,
    #[serde(default)]
    pub organizer: Option<GraphRecipient>,
    #[serde(default)]
    pub attendees: Vec<GraphAttendee>,
    #[serde(default)]
    pub body_preview: Option<String>,
    #[serde(default)]
    pub body: Option<GraphItemBody>,
    #[serde(default)]
    pub show_as: Option<String>,
    #[serde(default)]
    pub is_reminder_on: Option<bool>,
    #[serde(default)]
    pub reminder_minutes_before_start: Option<u32>,
}

impl GraphCalendarEvent {
    pub fn into_domain(self, account_id: &str) -> CalendarEvent {
        self.into_domain_with_calendar(account_id, None)
    }

    pub fn into_domain_with_calendar(
        self,
        account_id: &str,
        calendar_id: Option<&str>,
    ) -> CalendarEvent {
        let body_text = self.body.map(|b| b.content).or_else(|| self.body_preview.clone());
        CalendarEvent {
            account_id: account_id.to_string(),
            event_id: self.id,
            calendar_id: calendar_id.map(str::to_string),
            subject: self.subject.unwrap_or_default(),
            start_iso: self.start.map(|s| normalize_utc_iso(&s.date_time)).unwrap_or_default(),
            end_iso: self.end.map(|e| normalize_utc_iso(&e.date_time)).unwrap_or_default(),
            is_all_day: self.is_all_day,
            location: self.location.and_then(|l| l.display_name),
            organizer: self.organizer.map(GraphRecipient::into_domain),
            attendees: self
                .attendees
                .into_iter()
                .map(|a| {
                    EmailAddress::new(
                        a.email_address.name.unwrap_or_default(),
                        a.email_address.address.unwrap_or_default(),
                    )
                })
                .collect(),
            body_preview: self.body_preview,
            body_text,
            show_as: self.show_as,
            is_reminder_on: self.is_reminder_on,
            reminder_minutes_before_start: self.reminder_minutes_before_start,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphReminder {
    #[serde(default)]
    pub event_id: Option<String>,
    #[serde(default)]
    pub change_key: Option<String>,
    #[serde(default)]
    pub event_subject: Option<String>,
    #[serde(default)]
    pub event_location: Option<GraphLocation>,
    #[serde(default)]
    pub event_start_time: Option<GraphDateTimeZone>,
    #[serde(default)]
    pub event_end_time: Option<GraphDateTimeZone>,
    #[serde(default)]
    pub reminder_fire_time: Option<GraphDateTimeZone>,
}

impl GraphReminder {
    pub fn into_domain(self, account_id: &str, account_email: &str) -> Option<ReminderItem> {
        let event_id = self.event_id?.trim().to_string();
        if event_id.is_empty() {
            return None;
        }
        let start_iso = self
            .event_start_time
            .map(|s| normalize_utc_iso(&s.date_time))
            .unwrap_or_default();
        let end_iso = self
            .event_end_time
            .map(|e| normalize_utc_iso(&e.date_time))
            .unwrap_or_default();
        let fire_iso = self
            .reminder_fire_time
            .map(|f| normalize_utc_iso(&f.date_time))
            .unwrap_or_else(|| start_iso.clone());
        let event_start_unix = parse_iso8601_unix(&start_iso).unwrap_or(0);
        let fire_time_unix = parse_iso8601_unix(&fire_iso).unwrap_or(event_start_unix);
        Some(ReminderItem {
            account_id: account_id.to_string(),
            account_email: account_email.to_string(),
            event_id,
            change_key: self.change_key.unwrap_or_default(),
            subject: self
                .event_subject
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "(No subject)".into()),
            location: self
                .event_location
                .and_then(|l| l.display_name)
                .unwrap_or_default(),
            event_start_iso: start_iso,
            event_end_iso: end_iso,
            fire_time_iso: fire_iso,
            event_start_unix,
            fire_time_unix,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphContactFolder {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
}

impl GraphContactFolder {
    pub fn into_domain(self, account_id: &str) -> ContactFolderSummary {
        ContactFolderSummary {
            account_id: account_id.to_string(),
            folder_id: self.id,
            name: self.display_name,
            is_default: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphContact {
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub given_name: Option<String>,
    #[serde(default)]
    pub surname: Option<String>,
    #[serde(default)]
    pub email_addresses: Vec<GraphEmailAddress>,
    #[serde(default)]
    pub business_phones: Vec<String>,
    #[serde(default)]
    pub home_phones: Vec<String>,
    #[serde(default)]
    pub mobile_phone: Option<String>,
    #[serde(default)]
    pub company_name: Option<String>,
    #[serde(default)]
    pub job_title: Option<String>,
    #[serde(default)]
    pub personal_notes: Option<String>,
}

impl GraphContact {
    pub fn into_domain(self, account_id: &str) -> ContactItem {
        self.into_domain_with_folder(account_id, None)
    }

    pub fn into_domain_with_folder(
        self,
        account_id: &str,
        folder_id: Option<&str>,
    ) -> ContactItem {
        let mut phones: Vec<String> = Vec::new();
        for p in &self.business_phones {
            if !p.trim().is_empty() {
                phones.push(p.trim().to_string());
            }
        }
        if let Some(ref m) = self.mobile_phone {
            if !m.trim().is_empty() && !phones.iter().any(|p| p == m.trim()) {
                phones.push(m.trim().to_string());
            }
        }
        for p in &self.home_phones {
            if !p.trim().is_empty() && !phones.iter().any(|x| x == p.trim()) {
                phones.push(p.trim().to_string());
            }
        }
        let fallback_name = [
            self.given_name.as_deref().unwrap_or("").trim(),
            self.surname.as_deref().unwrap_or("").trim(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        let display_name = self
            .display_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_name);

        ContactItem {
            account_id: account_id.to_string(),
            contact_id: self.id,
            display_name,
            given_name: self.given_name,
            surname: self.surname,
            emails: self
                .email_addresses
                .into_iter()
                .filter_map(|e| e.address.filter(|s| !s.trim().is_empty()))
                .collect(),
            phones,
            mobile_phone: self.mobile_phone,
            business_phones: self.business_phones,
            home_phones: self.home_phones,
            company: self.company_name,
            job_title: self.job_title,
            notes: self.personal_notes,
            folder_id: folder_id.map(str::to_string),
        }
    }
}

fn normalize_utc_iso(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    if t.ends_with('Z') || t.ends_with('z') || (t.len() > 19 && (t[19..].contains('+') || t[19..].contains('-'))) {
        t.to_string()
    } else if t.len() >= 19 {
        format!("{}Z", &t[..19])
    } else {
        t.to_string()
    }
}

/// Minimal ISO-8601 UTC timestamp parser (`YYYY-MM-DDTHH:MM:SSZ`) returning Unix seconds.
pub fn parse_iso8601_unix(s: &str) -> Option<i64> {
    let trimmed = s.trim();
    if trimmed.len() < 19 {
        return None;
    }
    let b = trimmed.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let year: i64 = trimmed[0..4].parse().ok()?;
    let month: i64 = trimmed[5..7].parse().ok()?;
    let day: i64 = trimmed[8..10].parse().ok()?;
    let hour: i64 = trimmed[11..13].parse().ok()?;
    let min: i64 = trimmed[14..16].parse().ok()?;
    let sec: i64 = trimmed[17..19].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + min * 60 + sec)
}

/// Howard Hinnant's civil-date to days-since-1970-01-01 algorithm.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
