use crate::*;

#[tauri::command]
pub fn get_env_info(state: State<'_, AppState>) -> EnvInfo {
    EnvInfo {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        build_revision: env!("OO_BUILD_REVISION").to_string(),
        build_timestamp: env!("OO_BUILD_TIMESTAMP").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        openpst_version: openpst_rs::version().to_string(),
        image_scheme_origin: image_scheme_origin().to_string(),
        xdg_session_type: std::env::var("XDG_SESSION_TYPE").ok(),
        wayland_display: std::env::var("WAYLAND_DISPLAY").ok(),
        webkit_disable_dmabuf: std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").ok(),
        second_instance_count: state.second_instance_count.load(Ordering::Relaxed),
    }
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> AppSettings {
    lock_recover(&state.settings).clone()
}

#[tauri::command]
pub fn save_outlook_options(
    options: OutlookOptions,
    trust_center: TrustCenterSettings,
    confirm_permanent_delete: bool,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<AppSettings, String> {
    let saved = {
        let mut settings = lock_recover(&state.settings);
        let clean = options.sanitized();
        settings.mark_read_delay_ms = clean.read_pane_wait_seconds.saturating_mul(1000);
        settings.confirm_permanent_delete = confirm_permanent_delete;
        settings.options = clean;

        // Update Trust Center policy fields while preserving any trusted senders/domains added separately.
        settings.trust_center.block_external_images = trust_center.block_external_images;
        settings.trust_center.permit_safe_senders_download =
            trust_center.permit_safe_senders_download;
        settings.trust_center.block_encrypted_images = trust_center.block_encrypted_images;
        settings.trust_center.picture_memory_megapixels = match trust_center.picture_memory_megapixels
        {
            128 => 128,
            256 => 256,
            _ => 64,
        };
        settings.trust_center.filter_tracking_pixels = trust_center.filter_tracking_pixels;
        settings.trust_center.filter_css_beacons = trust_center.filter_css_beacons;

        settings
            .save_atomic(&state.config_files.settings)
            .map_err(|e| e.to_string())?;
        settings.clone()
    };
    state.bump_render_epoch();
    reconcile_tray_indicator(&app, &state);
    Ok(saved)
}

#[tauri::command]
pub fn import_original_openoutlook_options(
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<AppSettings, String> {
    let orig_dir = state
        .config_files
        .settings
        .parent()
        .ok_or_else(|| "Could not determine OpenOutlook config directory".to_string())?;
    let orig_path = orig_dir.join("options.json");
    let raw = std::fs::read_to_string(&orig_path).map_err(|e| {
        format!(
            "Could not read original OpenOutlook options at '{}': {e}",
            orig_path.display()
        )
    })?;
    let val: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Failed parsing original OpenOutlook options.json: {e}"))?;

    let b = |k: &str, def: bool| val.get(k).and_then(|v| v.as_bool()).unwrap_or(def);
    let u = |k: &str, def: u32| {
        val.get(k)
            .and_then(|v| v.as_u64())
            .map(|n| n as u32)
            .unwrap_or(def)
    };
    let s = |k: &str, def: &str| {
        val.get(k)
            .and_then(|v| v.as_str())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(def)
            .to_string()
    };

    let mut settings = lock_recover(&state.settings);
    let mut o = settings.options.clone();
    o.pst_backup_before_editing = b("PstBackupBeforeEditing", o.pst_backup_before_editing);
    o.compose_format = s("ComposeFormat", &o.compose_format);
    o.check_spelling_before_sending = b("CheckSpellingBeforeSending", o.check_spelling_before_sending);
    o.ignore_original_in_reply = b("IgnoreOriginalInReply", o.ignore_original_in_reply);
    o.play_sound = b("PlaySound", o.play_sound);
    o.change_mouse_pointer = b("ChangeMousePointer", o.change_mouse_pointer);
    o.taskbar_envelope_icon = b("TaskbarEnvelopeIcon", o.taskbar_envelope_icon);
    o.desktop_alert = b("DesktopAlert", o.desktop_alert);
    o.cleanup_recreate_hierarchy = b("CleanUpRecreateHierarchy", o.cleanup_recreate_hierarchy);
    o.cleanup_dont_move_unread = b("CleanUpDontMoveUnread", o.cleanup_dont_move_unread);
    o.cleanup_dont_move_categorized = b("CleanUpDontMoveCategorized", o.cleanup_dont_move_categorized);
    o.cleanup_dont_move_flagged = b("CleanUpDontMoveFlagged", o.cleanup_dont_move_flagged);
    o.cleanup_dont_move_signed = b("CleanUpDontMoveSigned", o.cleanup_dont_move_signed);
    o.cleanup_reply_keeps_original = b("CleanUpReplyKeepsOriginal", o.cleanup_reply_keeps_original);
    o.show_suggested_replies = b("ShowSuggestedReplies", o.show_suggested_replies);
    o.open_replies_in_new_window = b("OpenRepliesInNewWindow", o.open_replies_in_new_window);
    o.close_original_when_replying = b("CloseOriginalWhenReplying", o.close_original_when_replying);
    o.when_replying = s("WhenReplying", &o.when_replying);
    o.when_forwarding = s("WhenForwarding", &o.when_forwarding);
    o.auto_save_unsent = b("AutoSaveUnsent", o.auto_save_unsent);
    o.auto_save_minutes = u("AutoSaveMinutes", o.auto_save_minutes);
    o.unsent_save_folder = s("UnsentSaveFolder", &o.unsent_save_folder);
    o.reply_saves_to_same_folder = b("ReplySavesToSameFolder", o.reply_saves_to_same_folder);
    o.save_forwarded_messages = b("SaveForwardedMessages", o.save_forwarded_messages);
    o.save_sent_copies = b("SaveSentCopies", o.save_sent_copies);
    o.use_unicode_format = b("UseUnicodeFormat", o.use_unicode_format);
    o.default_importance = s("DefaultImportance", &o.default_importance);
    o.default_sensitivity = s("DefaultSensitivity", &o.default_sensitivity);
    o.mark_expired = b("MarkExpired", o.mark_expired);
    o.expire_after_days = u("ExpireAfterDays", o.expire_after_days);
    o.always_use_default_account = b("AlwaysUseDefaultAccount", o.always_use_default_account);
    o.commas_separate_recipients = b("CommasSeparateRecipients", o.commas_separate_recipients);
    o.automatic_name_checking = b("AutomaticNameChecking", o.automatic_name_checking);
    o.delete_meeting_responses = b("DeleteMeetingResponses", o.delete_meeting_responses);
    o.ctrl_enter_sends = b("CtrlEnterSends", o.ctrl_enter_sends);
    o.use_auto_complete_list = b("UseAutoCompleteList", o.use_auto_complete_list);
    o.warn_missing_attachment = b("WarnMissingAttachment", o.warn_missing_attachment);
    o.mention_suggestions = b("MentionSuggestions", o.mention_suggestions);
    o.request_delivery_receipt = b("RequestDeliveryReceipt", o.request_delivery_receipt);
    o.request_read_receipt = b("RequestReadReceipt", o.request_read_receipt);
    o.read_receipt_policy = s("ReadReceiptPolicy", &o.read_receipt_policy);
    o.auto_process_meetings = b("AutoProcessMeetings", o.auto_process_meetings);
    o.auto_update_sent_item = b("AutoUpdateSentItem", o.auto_update_sent_item);
    o.update_then_delete_responses = b("UpdateThenDeleteResponses", o.update_then_delete_responses);
    o.move_receipts_after_update = b("MoveReceiptsAfterUpdate", o.move_receipts_after_update);
    o.use_css = b("UseCss", o.use_css);
    o.reduce_message_size = b("ReduceMessageSize", o.reduce_message_size);
    o.uuencode_attachments = b("UuencodeAttachments", o.uuencode_attachments);
    o.wrap_at_character = u("WrapAtCharacter", o.wrap_at_character);
    o.remove_extra_line_breaks = b("RemoveExtraLineBreaks", o.remove_extra_line_breaks);
    o.rich_text_to_internet = s("RichTextToInternet", &o.rich_text_to_internet);
    o.show_paste_options = b("ShowPasteOptions", o.show_paste_options);
    o.show_next_previous_links = b("ShowNextPreviousLinks", o.show_next_previous_links);
    o.dont_auto_expand_conversations = b("DontAutoExpandConversations", o.dont_auto_expand_conversations);
    o.after_move_or_delete = s("AfterMoveOrDelete", &o.after_move_or_delete);
    o.mark_read_when_deleted = b("MarkReadWhenDeleted", o.mark_read_when_deleted);
    o.highlight_flagged_items = b("HighlightFlaggedItems", o.highlight_flagged_items);
    o.reader_colors_as_written = b("ReaderColorsAsWritten", o.reader_colors_as_written);
    o.read_pane_mark_on_view = b("ReadPaneMarkOnView", o.read_pane_mark_on_view);
    o.read_pane_wait_seconds = u("ReadPaneWaitSeconds", o.read_pane_wait_seconds);
    o.read_pane_mark_on_selection_change = b("ReadPaneMarkOnSelectionChange", o.read_pane_mark_on_selection_change);
    o.read_pane_single_key_reading = b("ReadPaneSingleKeyReading", o.read_pane_single_key_reading);
    o.read_pane_full_screen_portrait = b("ReadPaneFullScreenPortrait", o.read_pane_full_screen_portrait);
    o.read_pane_always_preview = b("ReadPaneAlwaysPreview", o.read_pane_always_preview);
    o.spell_ignore_uppercase = b("SpellIgnoreUppercase", o.spell_ignore_uppercase);
    o.spell_ignore_numbers = b("SpellIgnoreNumbers", o.spell_ignore_numbers);
    o.spell_ignore_internet_addresses = b("SpellIgnoreInternetAddresses", o.spell_ignore_internet_addresses);
    o.spell_flag_repeated_words = b("SpellFlagRepeatedWords", o.spell_flag_repeated_words);
    o.spell_french_accented_uppercase = b("SpellFrenchAccentedUppercase", o.spell_french_accented_uppercase);
    o.spell_main_dictionary_only = b("SpellMainDictionaryOnly", o.spell_main_dictionary_only);
    o.french_mode = s("FrenchMode", &o.french_mode);
    o.spanish_mode = s("SpanishMode", &o.spanish_mode);
    o.spell_check_as_you_type = b("SpellCheckAsYouType", o.spell_check_as_you_type);
    o.spell_mark_grammar_errors = b("SpellMarkGrammarErrors", o.spell_mark_grammar_errors);
    o.spell_frequently_confused_words = b("SpellFrequentlyConfusedWords", o.spell_frequently_confused_words);
    o.spell_grammar_with_spelling = b("SpellGrammarWithSpelling", o.spell_grammar_with_spelling);
    o.show_reminders = b("ShowReminders", o.show_reminders);
    o.reminder_sound = b("ReminderSound", o.reminder_sound);
    o.reminder_look_back_days = u("ReminderLookBackDays", o.reminder_look_back_days);
    o.reminder_check_minutes = u("ReminderCheckMinutes", o.reminder_check_minutes);
    o.new_mail_check_enabled = b("NewMailCheckEnabled", o.new_mail_check_enabled);
    o.new_mail_check_minutes = u("NewMailCheckMinutes", o.new_mail_check_minutes);

    settings.options = o.sanitized();
    settings.mark_read_delay_ms = settings.options.read_pane_wait_seconds.saturating_mul(1000);
    settings.trust_center.block_external_images =
        b("TrustDontDownloadPictures", settings.trust_center.block_external_images);
    settings.trust_center.block_encrypted_images =
        b("TrustDontDownloadSignedPictures", settings.trust_center.block_encrypted_images);
    settings.trust_center.picture_memory_megapixels = match u(
        "TrustPictureMemoryMegapixels",
        settings.trust_center.picture_memory_megapixels,
    ) {
        128 => 128,
        256 => 256,
        _ => 64,
    };

    settings
        .save_atomic(&state.config_files.settings)
        .map_err(|e| e.to_string())?;
    let cloned = settings.clone();
    drop(settings);
    state.bump_render_epoch();
    reconcile_tray_indicator(&app, &state);
    Ok(cloned)
}

#[tauri::command]
pub fn open_external_url(url: String, app: AppHandle) -> Result<(), String> {
    let safe_url = try_parse_link(&url).ok_or_else(|| {
        "Rejected link: only http://, https://, or mailto: URLs are allowed".to_string()
    })?;
    app.opener()
        .open_url(&safe_url, None::<&str>)
        .map_err(|e| format!("Failed opening external URL: {e}"))
}


#[tauri::command]
pub fn get_gpu_info(state: State<'_, AppState>) -> gpu_select::GpuInventory {
    gpu_select::get_gpu_inventory(&state.config_files.settings)
}

#[tauri::command]
pub fn exit_app(state: State<'_, AppState>, app: AppHandle) {
    request_clean_exit(&app, &state);
}

#[tauri::command]
pub async fn probe_secret_store() -> secret_probe::SecretProbeResult {
    secret_probe::run_secret_store_probe().await
}

#[tauri::command]
pub fn get_app_log(limit: Option<usize>, state: State<'_, AppState>) -> AppLogSnapshot {
    state
        .app_log
        .read_recent(limit.unwrap_or(app_log::DEFAULT_LOG_READ_LIMIT))
}

#[tauri::command]
pub fn clear_app_log(state: State<'_, AppState>) -> Result<(), String> {
    state.app_log.clear()
}

#[tauri::command]
pub fn open_app_log_folder(state: State<'_, AppState>, app: AppHandle) -> Result<String, String> {
    let log_path = state.app_log.path();
    let dir = log_path
        .parent()
        .ok_or_else(|| "Could not determine log directory.".to_string())?;
    oo_domain::ensure_private_dir(dir)
        .map_err(|e| format!("Failed creating log directory: {e}"))?;
    app.opener()
        .open_path(dir.to_string_lossy().as_ref(), None::<&str>)
        .map_err(|e| format!("Failed opening log folder: {e}"))?;
    Ok(format!("Opened log folder {}", dir.display()))
}

