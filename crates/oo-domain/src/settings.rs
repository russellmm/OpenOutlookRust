use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::models::AccountConfig;
use crate::paths::ensure_private_dir;

pub const CURRENT_SETTINGS_SCHEMA: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("I/O error accessing settings at '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed parsing settings JSON at '{path}': {source}")]
    Parse {
        path: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("failed serializing settings JSON: {0}")]
    Serialize(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingPanePosition {
    #[default]
    Right,
    Bottom,
    Off,
}

/// Trust Center privacy policy for HTML email rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustCenterSettings {
    #[serde(default = "default_true")]
    pub block_external_images: bool,
    #[serde(default = "default_true")]
    pub permit_safe_senders_download: bool,
    #[serde(default)]
    pub block_encrypted_images: bool,
    /// Decoded picture memory budget per message in megapixels: 64, 128, or 256.
    #[serde(default = "default_picture_memory_mp")]
    pub picture_memory_megapixels: u32,
    #[serde(default = "default_true")]
    pub filter_tracking_pixels: bool,
    #[serde(default = "default_true")]
    pub filter_css_beacons: bool,
    /// Lowercase email addresses allowed to auto-load external images.
    #[serde(default)]
    pub trusted_senders: Vec<String>,
    /// Lowercase sender domains allowed to auto-load external images.
    #[serde(default)]
    pub trusted_domains: Vec<String>,
}

impl Default for TrustCenterSettings {
    fn default() -> Self {
        Self {
            block_external_images: true,
            permit_safe_senders_download: true,
            block_encrypted_images: false,
            picture_memory_megapixels: default_picture_memory_mp(),
            filter_tracking_pixels: true,
            filter_css_beacons: true,
            trusted_senders: Vec::new(),
            trusted_domains: Vec::new(),
        }
    }
}

impl TrustCenterSettings {
    /// Returns `true` if `sender_email` is explicitly trusted by exact address or domain.
    pub fn is_sender_trusted(&self, sender_email: &str) -> bool {
        let norm = sender_email.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return false;
        }
        if self
            .trusted_senders
            .iter()
            .any(|s| s.trim().eq_ignore_ascii_case(&norm))
        {
            return true;
        }
        if let Some((_, domain)) = norm.split_once('@') {
            let domain = domain.trim();
            if !domain.is_empty()
                && self
                    .trusted_domains
                    .iter()
                    .any(|d| d.trim().trim_start_matches('@').eq_ignore_ascii_case(domain))
            {
                return true;
            }
        }
        false
    }

    pub fn add_trusted_sender(&mut self, sender_email: &str) {
        let norm = sender_email.trim().to_ascii_lowercase();
        if !norm.is_empty() && !self.trusted_senders.iter().any(|s| s == &norm) {
            self.trusted_senders.push(norm);
        }
    }

    pub fn remove_trusted_sender(&mut self, sender_email: &str) {
        let norm = sender_email.trim().to_ascii_lowercase();
        self.trusted_senders
            .retain(|s| !s.trim().eq_ignore_ascii_case(&norm));
    }

    pub fn add_trusted_domain(&mut self, domain: &str) {
        let norm = domain
            .trim()
            .trim_start_matches('@')
            .to_ascii_lowercase();
        if !norm.is_empty() && !self.trusted_domains.iter().any(|d| d == &norm) {
            self.trusted_domains.push(norm);
        }
    }

    pub fn remove_trusted_domain(&mut self, domain: &str) {
        let norm = domain
            .trim()
            .trim_start_matches('@')
            .to_ascii_lowercase();
        self.trusted_domains
            .retain(|d| !d.trim().trim_start_matches('@').eq_ignore_ascii_case(&norm));
    }
}

/// Classic Microsoft Outlook File → Options settings (General, Mail, Reading Pane,
/// Editor Options/Proofing, Calendar, Search, and Advanced).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlookOptions {
    // General & Appearance
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_text_size")]
    pub text_size: String,
    #[serde(default)]
    pub pst_backup_before_editing: bool,
    /// When enabled (and a system tray icon is available), clicking the main window close button
    /// hides OpenOutlook to the system tray instead of exiting. File → Exit and Tray → Quit
    /// always exit completely.
    #[serde(default)]
    pub close_to_tray: bool,

    // Mail → Compose messages
    #[serde(default = "default_compose_format")]
    pub compose_format: String,
    #[serde(default = "default_true")]
    pub check_spelling_before_sending: bool,
    #[serde(default = "default_true")]
    pub ignore_original_in_reply: bool,
    #[serde(default)]
    pub default_signature: String,

    // Mail → Message arrival
    #[serde(default)]
    pub play_sound: bool,
    #[serde(default)]
    pub change_mouse_pointer: bool,
    #[serde(default = "default_true")]
    pub taskbar_envelope_icon: bool,
    #[serde(default)]
    pub desktop_alert: bool,

    // Mail → Conversation Clean Up
    #[serde(default)]
    pub cleanup_folder: String,
    #[serde(default)]
    pub cleanup_recreate_hierarchy: bool,
    #[serde(default)]
    pub cleanup_dont_move_unread: bool,
    #[serde(default = "default_true")]
    pub cleanup_dont_move_categorized: bool,
    #[serde(default = "default_true")]
    pub cleanup_dont_move_flagged: bool,
    #[serde(default = "default_true")]
    pub cleanup_dont_move_signed: bool,
    #[serde(default = "default_true")]
    pub cleanup_reply_keeps_original: bool,

    // Mail → Replies and forwards
    #[serde(default)]
    pub show_suggested_replies: bool,
    #[serde(default)]
    pub open_replies_in_new_window: bool,
    #[serde(default)]
    pub close_original_when_replying: bool,
    #[serde(default = "default_include_original")]
    pub when_replying: String,
    #[serde(default = "default_include_original")]
    pub when_forwarding: String,

    // Mail → Save messages
    #[serde(default = "default_true")]
    pub auto_save_unsent: bool,
    #[serde(default = "default_3")]
    pub auto_save_minutes: u32,
    #[serde(default = "default_drafts")]
    pub unsent_save_folder: String,
    #[serde(default)]
    pub reply_saves_to_same_folder: bool,
    #[serde(default = "default_true")]
    pub save_forwarded_messages: bool,
    #[serde(default = "default_true")]
    pub save_sent_copies: bool,
    #[serde(default = "default_true")]
    pub use_unicode_format: bool,

    // Mail → Send messages
    #[serde(default = "default_normal")]
    pub default_importance: String,
    #[serde(default = "default_normal")]
    pub default_sensitivity: String,
    #[serde(default)]
    pub mark_expired: bool,
    #[serde(default)]
    pub expire_after_days: u32,
    #[serde(default)]
    pub always_use_default_account: bool,
    #[serde(default)]
    pub commas_separate_recipients: bool,
    #[serde(default = "default_true")]
    pub automatic_name_checking: bool,
    #[serde(default = "default_true")]
    pub delete_meeting_responses: bool,
    #[serde(default = "default_true")]
    pub ctrl_enter_sends: bool,
    #[serde(default = "default_true")]
    pub use_auto_complete_list: bool,
    #[serde(default = "default_true")]
    pub warn_missing_attachment: bool,
    #[serde(default = "default_true")]
    pub mention_suggestions: bool,

    // Mail → Tracking
    #[serde(default)]
    pub request_delivery_receipt: bool,
    #[serde(default)]
    pub request_read_receipt: bool,
    #[serde(default = "default_read_receipt_policy")]
    pub read_receipt_policy: String,
    #[serde(default = "default_true")]
    pub auto_process_meetings: bool,
    #[serde(default = "default_true")]
    pub auto_update_sent_item: bool,
    #[serde(default)]
    pub update_then_delete_responses: bool,
    #[serde(default)]
    pub move_receipts_after_update: bool,

    // Mail → Message format
    #[serde(default = "default_true")]
    pub use_css: bool,
    #[serde(default = "default_true")]
    pub reduce_message_size: bool,
    #[serde(default)]
    pub uuencode_attachments: bool,
    #[serde(default = "default_76")]
    pub wrap_at_character: u32,
    #[serde(default = "default_true")]
    pub remove_extra_line_breaks: bool,
    #[serde(default = "default_rtf_internet")]
    pub rich_text_to_internet: String,

    // Mail → Other
    #[serde(default = "default_true")]
    pub show_paste_options: bool,
    #[serde(default = "default_true")]
    pub show_next_previous_links: bool,
    #[serde(default)]
    pub dont_auto_expand_conversations: bool,
    #[serde(default = "default_after_move_delete")]
    pub after_move_or_delete: String,
    #[serde(default)]
    pub mark_read_when_deleted: bool,
    #[serde(default = "default_true")]
    pub highlight_flagged_items: bool,
    #[serde(default = "default_true")]
    pub reader_colors_as_written: bool,

    // Mail → Reading Pane dialog
    #[serde(default = "default_true")]
    pub read_pane_mark_on_view: bool,
    #[serde(default = "default_2")]
    pub read_pane_wait_seconds: u32,
    #[serde(default)]
    pub read_pane_mark_on_selection_change: bool,
    #[serde(default = "default_true")]
    pub read_pane_single_key_reading: bool,
    #[serde(default = "default_true")]
    pub read_pane_full_screen_portrait: bool,
    #[serde(default)]
    pub read_pane_always_preview: bool,

    // Mail → Editor Options (Proofing)
    #[serde(default = "default_true")]
    pub spell_ignore_uppercase: bool,
    #[serde(default = "default_true")]
    pub spell_ignore_numbers: bool,
    #[serde(default = "default_true")]
    pub spell_ignore_internet_addresses: bool,
    #[serde(default = "default_true")]
    pub spell_flag_repeated_words: bool,
    #[serde(default)]
    pub spell_french_accented_uppercase: bool,
    #[serde(default)]
    pub spell_main_dictionary_only: bool,
    #[serde(default = "default_french_mode")]
    pub french_mode: String,
    #[serde(default = "default_spanish_mode")]
    pub spanish_mode: String,
    #[serde(default = "default_true")]
    pub spell_check_as_you_type: bool,
    #[serde(default = "default_true")]
    pub spell_mark_grammar_errors: bool,
    #[serde(default = "default_true")]
    pub spell_frequently_confused_words: bool,
    #[serde(default)]
    pub spell_grammar_with_spelling: bool,

    // Calendar & Reminders
    #[serde(default = "default_true")]
    pub show_reminders: bool,
    #[serde(default = "default_true")]
    pub reminder_sound: bool,
    #[serde(default = "default_30")]
    pub reminder_look_back_days: u32,
    #[serde(default = "default_1")]
    pub reminder_check_minutes: u32,
    #[serde(default = "default_work_start")]
    pub calendar_work_start: String,
    #[serde(default = "default_work_end")]
    pub calendar_work_end: String,
    #[serde(default = "default_15")]
    pub calendar_default_reminder_mins: u32,

    // Search
    #[serde(default = "default_search_scope")]
    pub default_search_scope: String,
    #[serde(default)]
    pub search_include_deleted: bool,

    // Advanced → Send and receive & Exit
    #[serde(default = "default_true")]
    pub new_mail_check_enabled: bool,
    #[serde(default = "default_1")]
    pub new_mail_check_minutes: u32,
    #[serde(default)]
    pub empty_deleted_on_exit: bool,

    // Advanced → Display & GPU Rendering (Linux WebKitGTK)
    /// Preferred GPU for WebKitGTK rendering: `"auto"` (default display GPU),
    /// `"pci:vvvv:dddd"`, `"uuid:GPU-..."`, or `"system"`. Falls back to the
    /// default display GPU if the saved GPU is not present.
    #[serde(default = "default_gpu_auto")]
    pub webkit_gpu_preference: String,
    /// Disables WebKitGTK DMABUF renderer on NVIDIA + Wayland to prevent blank white windows.
    #[serde(default = "default_true")]
    pub webkit_disable_dmabuf_on_nvidia_wayland: bool,
}

impl Default for OutlookOptions {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            text_size: default_text_size(),
            pst_backup_before_editing: false,
            close_to_tray: false,
            compose_format: default_compose_format(),
            check_spelling_before_sending: true,
            ignore_original_in_reply: true,
            default_signature: String::new(),
            play_sound: false,
            change_mouse_pointer: false,
            taskbar_envelope_icon: true,
            desktop_alert: false,
            cleanup_folder: String::new(),
            cleanup_recreate_hierarchy: false,
            cleanup_dont_move_unread: false,
            cleanup_dont_move_categorized: true,
            cleanup_dont_move_flagged: true,
            cleanup_dont_move_signed: true,
            cleanup_reply_keeps_original: true,
            show_suggested_replies: false,
            open_replies_in_new_window: false,
            close_original_when_replying: false,
            when_replying: default_include_original(),
            when_forwarding: default_include_original(),
            auto_save_unsent: true,
            auto_save_minutes: 3,
            unsent_save_folder: default_drafts(),
            reply_saves_to_same_folder: false,
            save_forwarded_messages: true,
            save_sent_copies: true,
            use_unicode_format: true,
            default_importance: default_normal(),
            default_sensitivity: default_normal(),
            mark_expired: false,
            expire_after_days: 0,
            always_use_default_account: false,
            commas_separate_recipients: false,
            automatic_name_checking: true,
            delete_meeting_responses: true,
            ctrl_enter_sends: true,
            use_auto_complete_list: true,
            warn_missing_attachment: true,
            mention_suggestions: true,
            request_delivery_receipt: false,
            request_read_receipt: false,
            read_receipt_policy: default_read_receipt_policy(),
            auto_process_meetings: true,
            auto_update_sent_item: true,
            update_then_delete_responses: false,
            move_receipts_after_update: false,
            use_css: true,
            reduce_message_size: true,
            uuencode_attachments: false,
            wrap_at_character: 76,
            remove_extra_line_breaks: true,
            rich_text_to_internet: default_rtf_internet(),
            show_paste_options: true,
            show_next_previous_links: true,
            dont_auto_expand_conversations: false,
            after_move_or_delete: default_after_move_delete(),
            mark_read_when_deleted: false,
            highlight_flagged_items: true,
            reader_colors_as_written: true,
            read_pane_mark_on_view: true,
            read_pane_wait_seconds: 2,
            read_pane_mark_on_selection_change: false,
            read_pane_single_key_reading: true,
            read_pane_full_screen_portrait: true,
            read_pane_always_preview: false,
            spell_ignore_uppercase: true,
            spell_ignore_numbers: true,
            spell_ignore_internet_addresses: true,
            spell_flag_repeated_words: true,
            spell_french_accented_uppercase: false,
            spell_main_dictionary_only: false,
            french_mode: default_french_mode(),
            spanish_mode: default_spanish_mode(),
            spell_check_as_you_type: true,
            spell_mark_grammar_errors: true,
            spell_frequently_confused_words: true,
            spell_grammar_with_spelling: false,
            show_reminders: true,
            reminder_sound: true,
            reminder_look_back_days: 30,
            reminder_check_minutes: 1,
            calendar_work_start: default_work_start(),
            calendar_work_end: default_work_end(),
            calendar_default_reminder_mins: 15,
            default_search_scope: default_search_scope(),
            search_include_deleted: false,
            new_mail_check_enabled: true,
            new_mail_check_minutes: 1,
            empty_deleted_on_exit: false,
            webkit_gpu_preference: default_gpu_auto(),
            webkit_disable_dmabuf_on_nvidia_wayland: true,
        }
    }
}

impl OutlookOptions {
    /// Clamps numeric fields and normalizes enum-like strings to valid Classic Outlook values.
    pub fn sanitized(mut self) -> Self {
        self.theme = if self.theme == "dark" {
            "dark".into()
        } else {
            "light".into()
        };
        self.text_size = match self.text_size.as_str() {
            "small" | "large" => self.text_size,
            _ => "normal".into(),
        };
        self.compose_format = if self.compose_format == "Plain Text" {
            "Plain Text".into()
        } else {
            "HTML".into()
        };
        self.auto_save_minutes = self.auto_save_minutes.clamp(1, 99);
        self.expire_after_days = self.expire_after_days.clamp(0, 3650);
        self.wrap_at_character = self.wrap_at_character.clamp(25, 700);
        self.read_pane_wait_seconds = self.read_pane_wait_seconds.clamp(0, 300);
        self.reminder_look_back_days = self.reminder_look_back_days.clamp(1, 90);
        self.reminder_check_minutes = self.reminder_check_minutes.clamp(1, 60);
        self.calendar_default_reminder_mins = self.calendar_default_reminder_mins.clamp(0, 1440);
        self.new_mail_check_minutes = self.new_mail_check_minutes.clamp(1, 60);
        self.default_search_scope = match self.default_search_scope.as_str() {
            "folder" | "body" => self.default_search_scope,
            _ => "all".into(),
        };
        let pref = self.webkit_gpu_preference.trim();
        self.webkit_gpu_preference = if pref.is_empty()
            || pref.eq_ignore_ascii_case("auto")
        {
            "auto".into()
        } else if pref.eq_ignore_ascii_case("system") {
            "system".into()
        } else if pref.starts_with("pci:") || pref.starts_with("uuid:") {
            pref.to_string()
        } else {
            "auto".into()
        };
        self
    }
}

/// Top-level non-secret application settings persisted to `settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub reading_pane: ReadingPanePosition,
    #[serde(default = "default_mark_read_ms")]
    pub mark_read_delay_ms: u32,
    #[serde(default = "default_true")]
    pub confirm_permanent_delete: bool,
    #[serde(default)]
    pub trust_center: TrustCenterSettings,
    #[serde(default)]
    pub options: OutlookOptions,
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
    #[serde(default)]
    pub default_account_id: Option<String>,
    #[serde(default)]
    pub pinned_pst_paths: Vec<PathBuf>,
    #[serde(default)]
    pub editable_pst_paths: Vec<PathBuf>,
    #[serde(default)]
    pub store_order: Vec<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SETTINGS_SCHEMA,
            reading_pane: ReadingPanePosition::Right,
            mark_read_delay_ms: default_mark_read_ms(),
            confirm_permanent_delete: true,
            trust_center: TrustCenterSettings::default(),
            options: OutlookOptions::default(),
            accounts: Vec::new(),
            default_account_id: None,
            pinned_pst_paths: Vec::new(),
            editable_pst_paths: Vec::new(),
            store_order: Vec::new(),
        }
    }
}

impl AppSettings {
    pub fn is_pst_editable(&self, path: &Path) -> bool {
        self.editable_pst_paths.iter().any(|p| p == path)
    }

    pub fn set_pst_editable(&mut self, path: &Path, editable: bool) {
        self.editable_pst_paths.retain(|p| p != path);
        if editable {
            self.editable_pst_paths.push(path.to_path_buf());
        }
    }
    /// Loads settings from `path`, returning `AppSettings::default()` if the file does not exist.
    pub fn load_or_default(path: &Path) -> Result<Self, SettingsError> {
        match fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|source| SettingsError::Parse {
                path: path.display().to_string(),
                source,
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(SettingsError::Io {
                path: path.display().to_string(),
                source,
            }),
        }
    }

    /// Atomically persists settings as pretty-printed JSON (`0600` on Unix) via temp-file + rename.
    pub fn save_atomic(&self, path: &Path) -> Result<(), SettingsError> {
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent).map_err(|source| SettingsError::Io {
                path: parent.display().to_string(),
                source,
            })?;
        }
        let json = serde_json::to_string_pretty(self)?;
        let tmp = temp_sibling_path(path);

        let write_res = (|| -> std::io::Result<()> {
            let mut opts = OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp)?;
            file.write_all(json.as_bytes())?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, path)?;
            Ok(())
        })();

        if let Err(source) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(SettingsError::Io {
                path: path.display().to_string(),
                source,
            });
        }
        Ok(())
    }
}

fn temp_sibling_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(format!(".tmp.{}", std::process::id()));
    PathBuf::from(os)
}

fn default_true() -> bool {
    true
}

fn default_schema_version() -> u32 {
    CURRENT_SETTINGS_SCHEMA
}

fn default_mark_read_ms() -> u32 {
    2000
}

fn default_picture_memory_mp() -> u32 {
    64
}

fn default_theme() -> String {
    "light".into()
}

fn default_text_size() -> String {
    "normal".into()
}

fn default_compose_format() -> String {
    "HTML".into()
}

fn default_include_original() -> String {
    "Include original message text".into()
}

fn default_drafts() -> String {
    "Drafts".into()
}

fn default_normal() -> String {
    "Normal".into()
}

fn default_read_receipt_policy() -> String {
    "Never send a read receipt".into()
}

fn default_rtf_internet() -> String {
    "Convert to HTML format".into()
}

fn default_after_move_delete() -> String {
    "return to the current folder".into()
}

fn default_french_mode() -> String {
    "Traditional and new spellings".into()
}

fn default_spanish_mode() -> String {
    "Tuteo verb forms only".into()
}

fn default_work_start() -> String {
    "08:00".into()
}

fn default_work_end() -> String {
    "17:00".into()
}

fn default_search_scope() -> String {
    "all".into()
}
fn default_gpu_auto() -> String {
    "auto".into()
}

fn default_1() -> u32 {
    1
}

fn default_2() -> u32 {
    2
}

fn default_3() -> u32 {
    3
}

fn default_15() -> u32 {
    15
}

fn default_30() -> u32 {
    30
}

fn default_76() -> u32 {
    76
}
