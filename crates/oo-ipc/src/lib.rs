//! Shared, `wasm32`-compatible IPC DTOs and UI constants for OpenOutlookRust.
//!
//! Both `openoutlook-desktop` (Tauri backend) and `oo-ui-wasm` (Rust-WASM frontend)
//! import these exact types so wire-schema drift becomes a compile-time error.

use serde::{Deserialize, Deserializer, Serialize};

/// Message-list columns that can be reordered and resized, in default order:
/// the five standard columns, then the Field Chooser columns.
pub const LIST_COLUMN_KEYS: [&str; 11] = [
    "sender",
    "subject",
    "folder",
    "date",
    "size",
    "to",
    "cc",
    "sent",
    "importance",
    "conversation",
    "message_class",
];

/// Columns shown when the user has not customized the Field Chooser.
pub const LIST_DEFAULT_VISIBLE: [&str; 5] = ["sender", "subject", "folder", "date", "size"];

/// Width limits (px) for a resized message-list column.
pub const LIST_COLUMN_MIN_WIDTH: u32 = 40;
pub const LIST_COLUMN_MAX_WIDTH: u32 = 1200;

/// Deserializes JSON `null` as `T::default()` while keeping normal values intact.
pub fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Environment & build metadata returned by `get_env_info`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvInfo {
    #[serde(deserialize_with = "null_as_default")]
    pub app_version: String,
    #[serde(deserialize_with = "null_as_default")]
    pub build_revision: String,
    #[serde(deserialize_with = "null_as_default")]
    pub build_timestamp: String,
    #[serde(deserialize_with = "null_as_default")]
    pub os: String,
    #[serde(deserialize_with = "null_as_default")]
    pub arch: String,
    #[serde(deserialize_with = "null_as_default")]
    pub openpst_version: String,
    #[serde(deserialize_with = "null_as_default")]
    pub image_scheme_origin: String,
    pub xdg_session_type: Option<String>,
    pub wayland_display: Option<String>,
    pub webkit_disable_dmabuf: Option<String>,
    pub second_instance_count: u64,
}

impl EnvInfo {
    pub fn revision_str(&self) -> &str {
        &self.build_revision
    }

    pub fn xdg_session(&self) -> &str {
        self.xdg_session_type.as_deref().unwrap_or("")
    }
}

/// Summary returned when mounting/creating a store (`open_pst_readonly`, `open_account_mirror`, etc.).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoreSummary {
    pub store_id: String,
    pub path: String,
    pub display_name: String,
    pub writable: bool,
    pub is_sample: bool,
    pub account_id: Option<String>,
    pub journal_pending: bool,
    pub ipm_root: u32,
}

/// Row displayed in Account Settings → Data Files (`list_data_files`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DataFileRow {
    pub store_id: String,
    pub name: String,
    pub location: String,
    pub size_bytes: u64,
    pub kind: String,
    pub status: String,
    pub writable: bool,
    pub is_default: bool,
    pub can_enable_editing: bool,
    pub account_id: Option<String>,
}

/// Generic action response (`delete_messages`, `move_messages`, `set_message_state`, etc.).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActionResult {
    pub ok: bool,
    pub simulated: bool,
    pub message: String,
}

/// Result of `create_folder`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CreateFolderResult {
    pub ok: bool,
    pub simulated: bool,
    pub nid: Option<u32>,
    pub name: String,
    pub message: String,
}

/// Result of cross-store or same-store `transfer_messages`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransferResultDto {
    pub ok: bool,
    pub transferred: usize,
    pub removed: usize,
    pub failed: usize,
    pub message: String,
}

/// Non-secret summary of configured OAuth client IDs (`get_oauth_config_status`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuthConfigStatus {
    pub microsoft_client_id: String,
    pub microsoft_tenant: String,
    pub google_client_id: String,
    pub google_has_secret: bool,
    pub config_path: String,
}

/// Summary returned by `sync_account`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncSummary {
    pub account_id: String,
    pub email: String,
    pub folders_mapped: usize,
    pub imported: usize,
    pub updated: usize,
    pub removed: usize,
    pub pushed_ops: usize,
    pub calendar_count: usize,
    pub contacts_count: usize,
    pub detail: String,
}

/// Summary counts returned by `get_junk_summary`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JunkListsSummary {
    pub safe_senders: usize,
    pub safe_domains: usize,
    pub blocked_senders: usize,
    pub blocked_domains: usize,
    pub keywords_count: usize,
    pub threshold: u32,
}

/// Attachment entry exchanged between backend and Compose window.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ComposeAttachmentDto {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub path: Option<String>,
    pub base64_data: Option<String>,
    pub source_store_id: Option<String>,
    pub source_msg_nid: Option<u32>,
    pub source_att_index: Option<u32>,
}

/// Prefill payload for Draft / Reply / Reply All / Forward compose windows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftComposeData {
    pub nid: Option<u32>,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub html: String,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    pub server_draft_id: Option<String>,
    pub attachments: Vec<ComposeAttachmentDto>,
}

/// Result of `save_compose_draft`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SaveDraftResult {
    pub saved: bool,
    pub nid: Option<u32>,
    pub server_draft_id: Option<String>,
    pub message: String,
}

/// A single plain-text segment extracted from Compose (subject input or a body DOM Text node / line).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpellTextSegment {
    pub segment_id: u32,
    pub field: String,
    pub text: String,
}

/// Kind of spelling issue flagged in Compose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpellIssueKind {
    #[default]
    Misspelling,
    RepeatedWord,
}

/// A single flagged word/repetition with exact UTF-16 offsets matching DOM `Text` / `<input>` indices.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpellIssue {
    pub segment_id: u32,
    pub field: String,
    pub kind: SpellIssueKind,
    pub word: String,
    pub start_utf16: u32,
    pub end_utf16: u32,
    pub context: String,
    pub suggestions: Vec<String>,
}

/// Result returned by `check_compose_spelling`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpellCheckResult {
    pub issues: Vec<SpellIssue>,
    pub dictionary_available: bool,
    pub language: String,
}

/// A single structured log record persisted in `openoutlook-rust.log` and streamed to the UI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppLogEntry {
    pub ts: String,
    /// `"info"`, `"ok"`, `"warn"`, or `"err"`.
    pub level: String,
    /// Short subsystem tag such as `"sync"`, `"startup"`, `"outbox"`, `"auth"`, `"app"`.
    pub source: String,
    pub message: String,
}

/// Snapshot returned by `get_app_log`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppLogSnapshot {
    pub path: String,
    pub entries: Vec<AppLogEntry>,
}

/// Live runtime authentication state for a connected cloud account (`get_account_auth_states`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountAuthState {
    pub account_id: String,
    pub auth_expired: bool,
    pub error: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_info_roundtrips_with_null_optional_fields() {
        let env = EnvInfo {
            app_version: "0.1.35".into(),
            build_revision: "60".into(),
            build_timestamp: "2026-12-10".into(),
            os: "windows".into(),
            arch: "x86_64".into(),
            openpst_version: "0.1.35".into(),
            image_scheme_origin: "http://oo-img.localhost".into(),
            xdg_session_type: None,
            wayland_display: None,
            webkit_disable_dmabuf: None,
            second_instance_count: 0,
        };
        let json = serde_json::to_string(&env).expect("serialize");
        let parsed: EnvInfo = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, env);
    }

    #[test]
    fn list_column_defaults_are_subset_of_keys() {
        for def in LIST_DEFAULT_VISIBLE {
            assert!(
                LIST_COLUMN_KEYS.contains(&def),
                "default visible column {def} missing from LIST_COLUMN_KEYS"
            );
        }
    }

    #[test]
    fn shared_ipc_dtos_roundtrip_json() {
        let row = DataFileRow {
            store_id: "pst:archive".into(),
            name: "Archive.pst".into(),
            location: "C:\\Mail\\Archive.pst".into(),
            size_bytes: 1_048_576,
            kind: "pst".into(),
            status: "editable".into(),
            writable: true,
            is_default: false,
            can_enable_editing: true,
            account_id: None,
        };
        assert_eq!(
            serde_json::from_str::<DataFileRow>(&serde_json::to_string(&row).unwrap()).unwrap(),
            row
        );

        let draft = DraftComposeData {
            nid: Some(42),
            to: "alice@example.com".into(),
            subject: "Hello".into(),
            html: "<p>Hi</p>".into(),
            attachments: vec![ComposeAttachmentDto {
                id: "att-1".into(),
                filename: "report.pdf".into(),
                mime_type: "application/pdf".into(),
                size_bytes: 512,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            serde_json::from_str::<DraftComposeData>(&serde_json::to_string(&draft).unwrap())
                .unwrap(),
            draft
        );

        let tr = TransferResultDto {
            ok: true,
            transferred: 3,
            removed: 3,
            failed: 0,
            message: "Moved 3".into(),
        };
        assert_eq!(
            serde_json::from_str::<TransferResultDto>(&serde_json::to_string(&tr).unwrap())
                .unwrap(),
            tr
        );

        let spell = SpellCheckResult {
            issues: vec![SpellIssue {
                segment_id: 0,
                field: "subject".into(),
                kind: SpellIssueKind::Misspelling,
                word: "checkk".into(),
                start_utf16: 6,
                end_utf16: 12,
                context: "spell checkk".into(),
                suggestions: vec!["check".into()],
            }],
            dictionary_available: true,
            language: "en-US".into(),
        };
        assert_eq!(
            serde_json::from_str::<SpellCheckResult>(&serde_json::to_string(&spell).unwrap())
                .unwrap(),
            spell
        );

        let log_snap = AppLogSnapshot {
            path: "/tmp/openoutlook-rust.log".into(),
            entries: vec![AppLogEntry {
                ts: "2026-12-13 21:45:00".into(),
                level: "err".into(),
                source: "sync".into(),
                message: "Token refresh failed".into(),
            }],
        };
        assert_eq!(
            serde_json::from_str::<AppLogSnapshot>(&serde_json::to_string(&log_snap).unwrap())
                .unwrap(),
            log_snap
        );

        let auth_st = AccountAuthState {
            account_id: "google:alice@gmail.com".into(),
            auth_expired: true,
            error: "Token refresh failed (HTTP 400): invalid_grant".into(),
        };
        assert_eq!(
            serde_json::from_str::<AccountAuthState>(&serde_json::to_string(&auth_st).unwrap())
                .unwrap(),
            auth_st
        );
    }
}
