// Headless Test Harness — Stateful Mock Tauri v2 IPC + Dummy Accounts & Stores
// Injected BEFORE main.js / boot-*.js exclusively by scripts/test-frontend-headless.ps1.
// Never touches real accounts, PSTs, credentials, or production frontend files.

(function () {
  "use strict";

  const ipcLog = [];
  const testErrors = [];
  const eventListeners = new Map(); // eventName -> [cb]
  const promptQueue = [];
  const confirmQueue = [];

  window.__OO_IPC_LOG = ipcLog;
  window.__OO_TEST_ERRORS = testErrors;
  window.__OO_MOCK_PROMPT = (val) => promptQueue.push(val);
  window.__OO_MOCK_CONFIRM = (val) => confirmQueue.push(Boolean(val));

  window.addEventListener("error", (e) => {
    testErrors.push(`window.error: ${e.message || e.error}`);
  });
  window.addEventListener("unhandledrejection", (e) => {
    testErrors.push(`unhandledrejection: ${e.reason}`);
  });
  const origConsoleError = console.error.bind(console);
  console.error = (...args) => {
    testErrors.push(`console.error: ${args.map(String).join(" ")}`);
    origConsoleError(...args);
  };

  window.prompt = (msg, defVal) => {
    if (promptQueue.length > 0) return promptQueue.shift();
    return defVal !== undefined ? String(defVal) : "New Test Folder";
  };
  window.confirm = (_msg) => {
    if (confirmQueue.length > 0) return confirmQueue.shift();
    return true;
  };
  window.alert = (_msg) => {};
  window.print = () => {
    ipcLog.push({ cmd: "__window_print__", args: {} });
  };

  // ==================== DUMMY ACCOUNTS, STORES & DATA ====================

  const RULE_CATALOG = [
    { id: "HighImportance", name: "High Importance", category: "Core", description: "Messages marked High Importance", default_junk_on: true, default_inbox_on: false },
    { id: "MissingTo", name: "Missing To Header", category: "Core", description: "No To recipient listed", default_junk_on: true, default_inbox_on: false },
    { id: "OnBehalfOf", name: "Sent On Behalf Of", category: "Core", description: "Sender differs from From", default_junk_on: false, default_inbox_on: false },
    { id: "Flagged", name: "Flagged", category: "Core", description: "Pre-flagged incoming mail", default_junk_on: true, default_inbox_on: false },
    { id: "WithBcc", name: "With Bcc", category: "Core", description: "Hidden Bcc recipient", default_junk_on: false, default_inbox_on: false },
    { id: "NotToMe", name: "Not Addressed To Me", category: "Core", description: "Own address absent from To/Cc", default_junk_on: true, default_inbox_on: false },
    { id: "Unauthenticated", name: "Unauthenticated (SPF/DKIM/DMARC)", category: "Header", description: "Failed mail auth", default_junk_on: true, default_inbox_on: true },
    { id: "FakeSenderAddress", name: "Fake Sender Address", category: "Header", description: "Malformed sender address", default_junk_on: true, default_inbox_on: true },
    { id: "Impersonation", name: "Brand Impersonation", category: "Header", description: "Spoofed well-known brand", default_junk_on: true, default_inbox_on: true },
    { id: "HiddenText", name: "Hidden Unicode Text", category: "Subject", description: "Zero-width / bidi characters", default_junk_on: true, default_inbox_on: true },
    { id: "Invitations", name: "Unsolicited Calendar Invites", category: "Header", description: "Unexpected text/calendar", default_junk_on: false, default_inbox_on: false },
    { id: "Crowd", name: "Large Recipient Crowd", category: "Header", description: "Too many recipients", default_junk_on: false, default_inbox_on: false },
    { id: "ForeignScript", name: "Foreign Script", category: "Subject", description: "Unexpected character set", default_junk_on: false, default_inbox_on: false },
    { id: "UsernameInSubject", name: "Username in Subject", category: "Subject", description: "Local mailbox name in subject", default_junk_on: true, default_inbox_on: false },
    { id: "EmojiSubject", name: "Emoji in Subject", category: "Subject", description: "Promotional emojis in subject", default_junk_on: false, default_inbox_on: false },
    { id: "Bulk", name: "Bulk Mail (BCL)", category: "Header", description: "High Bulk Complaint Level", default_junk_on: true, default_inbox_on: false },
    { id: "FreeMail", name: "Free Webmail Sender", category: "Header", description: "Bulk from freemail domain", default_junk_on: false, default_inbox_on: false },
    { id: "RandomCode", name: "Random Code Subject", category: "Subject", description: "Obfuscated random codes", default_junk_on: true, default_inbox_on: false },
    { id: "RandomMailer", name: "Suspicious X-Mailer", category: "Header", description: "Randomised mailer header", default_junk_on: true, default_inbox_on: false },
  ];

  const makeRuleSet = (isInbox) => {
    const out = { crowd_size: 10, bulk_level: 5 };
    const map = {
      HighImportance: "delete_high_importance",
      MissingTo: "delete_missing_to",
      OnBehalfOf: "delete_on_behalf_of",
      Flagged: "delete_flagged",
      WithBcc: "delete_with_bcc",
      NotToMe: "delete_not_to_me",
      Unauthenticated: "delete_unauthenticated",
      FakeSenderAddress: "delete_fake_sender_address",
      Impersonation: "delete_impersonation",
      HiddenText: "delete_hidden_text",
      Invitations: "delete_invitations",
      Crowd: "delete_crowd",
      ForeignScript: "delete_foreign_script",
      UsernameInSubject: "delete_username_in_subject",
      EmojiSubject: "delete_emoji_subject",
      Bulk: "delete_bulk",
      FreeMail: "delete_free_mail",
      RandomCode: "delete_random_code",
      RandomMailer: "delete_random_mailer",
    };
    for (const r of RULE_CATALOG) {
      out[map[r.id]] = isInbox ? r.default_inbox_on : r.default_junk_on;
    }
    return out;
  };

  const state = {
    uiState: {
      theme: "light",
      list_density: "grid",
      sort_field: "date",
      sort_dir: "desc",
      group_by_date: true,
      reader_zoom: 100,
      folders_width: 240,
      list_width: 440,
      collapsed_stores: [],
      collapsed_folders: [],
      calendar_view: "week",
      people_view: "people",
    },
    accounts: [
      {
        id: "acct-ms-1",
        provider: "microsoft",
        email: "alice.tester@outlook.com",
        display_name: "Alice Tester",
        sync_months: 12,
      },
      {
        id: "acct-gg-1",
        provider: "google",
        email: "alice.work@gmail.com",
        display_name: "Alice Work",
        sync_months: 6,
      },
    ],
    settings: {
      default_account_id: "acct-ms-1",
      confirm_permanent_delete: true,
      trust_center: {
        block_external_images: true,
        permit_safe_senders_download: true,
        picture_memory_megapixels: 64,
        trusted_senders: ["news@rust-lang.org"],
        trusted_domains: ["github.com"],
      },
      options: {
        ui_text_size: "normal",
        new_mail_check_minutes: 3,
        taskbar_envelope_icon: true,
        show_reminders: true,
        reminder_check_minutes: 5,
        calendar_work_start: "08:00",
        calendar_work_end: "17:00",
        calendar_default_reminder_mins: 15,
        read_pane_mark_on_view: true,
        read_pane_wait_seconds: 2,
        read_pane_mark_on_selection_change: false,
        read_pane_single_key_reading: true,
        read_pane_full_screen_portrait: true,
        read_pane_always_preview: false,
        default_signature: "",
        auto_save_drafts: true,
        auto_save_minutes: 3,
        mark_expired_enabled: false,
        expire_days: 14,
        new_mail_check_enabled: true,
        read_receipt_policy: "Never send a read receipt",
        spell_ignore_uppercase: true,
        spell_ignore_numbers: true,
        spell_ignore_internet_addresses: true,
        spell_flag_repeated_words: true,
        spell_french_accented_uppercase: false,
        spell_main_dictionary_only: false,
        french_mode: "Traditional and new spellings",
        spanish_mode: "Tuteo verb forms only",
        spell_check_as_you_type: true,
        spell_mark_grammar_errors: true,
        spell_frequently_confused_words: true,
        spell_grammar_with_spelling: false,
        webkit_gpu_preference: "auto",
        webkit_disable_dmabuf_on_nvidia_wayland: true,
      },
    },
    stores: [
      {
        store_id: "acct:acct-ms-1",
        display_name: "alice.tester@outlook.com",
        kind: "account",
        writable: true,
        account_id: "acct-ms-1",
        ipm_root: 100,
        path: "C:\\DummyMirrors\\alice_tester_outlook_com.pst",
        size_bytes: 18450432,
        status: "up to date",
        can_enable_editing: false,
        folders: [
          {
            info: { nid: 101, name: "Inbox", unread_count: 2, total_count: 3 },
            children: [
              { info: { nid: 107, name: "Projects", unread_count: 0, total_count: 1 }, children: [] },
            ],
          },
          { info: { nid: 102, name: "Sent Items", unread_count: 0, total_count: 1 }, children: [] },
          { info: { nid: 103, name: "Drafts", unread_count: 0, total_count: 0 }, children: [] },
          { info: { nid: 104, name: "Junk Email", unread_count: 2, total_count: 2 }, children: [] },
          { info: { nid: 105, name: "Deleted Items", unread_count: 0, total_count: 0 }, children: [] },
          { info: { nid: 106, name: "Archive", unread_count: 0, total_count: 0 }, children: [] },
        ],
      },
      {
        store_id: "acct:acct-gg-1",
        display_name: "alice.work@gmail.com",
        kind: "account",
        writable: true,
        account_id: "acct-gg-1",
        ipm_root: 200,
        path: "C:\\DummyMirrors\\alice_work_gmail_com.pst",
        size_bytes: 9120256,
        status: "up to date",
        can_enable_editing: false,
        folders: [
          { info: { nid: 201, name: "Inbox", unread_count: 1, total_count: 1 }, children: [] },
          { info: { nid: 202, name: "Sent", unread_count: 0, total_count: 0 }, children: [] },
          { info: { nid: 203, name: "Drafts", unread_count: 0, total_count: 0 }, children: [] },
          { info: { nid: 204, name: "Spam", unread_count: 0, total_count: 0 }, children: [] },
          { info: { nid: 205, name: "Trash", unread_count: 0, total_count: 0 }, children: [] },
        ],
      },
      {
        store_id: "pst:C:\\DummyArchives\\Archive_2025.pst",
        display_name: "Archive_2025.pst",
        kind: "pst",
        writable: false,
        account_id: null,
        ipm_root: 300,
        path: "C:\\DummyArchives\\Archive_2025.pst",
        size_bytes: 4210688,
        status: "read-only",
        can_enable_editing: true,
        folders: [
          { info: { nid: 301, name: "Inbox", unread_count: 0, total_count: 1 }, children: [] },
          { info: { nid: 302, name: "Tax 2025", unread_count: 0, total_count: 0 }, children: [] },
        ],
      },
    ],
    messagesByFolder: {
      "acct:acct-ms-1:101": [
        {
          nid: 1001,
          store_id: "acct:acct-ms-1",
          folder_nid: 101,
          subject: "Q4 Budget Proposal",
          sender_name: "Carol Designer",
          sender_email: "carol@example.org",
          received_iso: "2026-12-09T07:30:00Z",
          display_date: "12/9/2026 7:30 AM",
          size: 48200,
          size_text: "47.1 KB",
          flags: 0, // unread
          is_read: false,
          has_attachments: true,
          flag_status: 0,
        },
        {
          nid: 1002,
          store_id: "acct:acct-ms-1",
          folder_nid: 101,
          subject: "Rust 1.90 Release Notes",
          sender_name: "Rust Team",
          sender_email: "news@rust-lang.org",
          received_iso: "2026-12-08T18:15:00Z",
          display_date: "12/8/2026 6:15 PM",
          size: 19400,
          size_text: "18.9 KB",
          flags: 1, // read
          is_read: true,
          has_attachments: false,
          flag_status: 2,
        },
      ],
      "acct:acct-ms-1:104": [
        {
          nid: 1401,
          store_id: "acct:acct-ms-1",
          folder_nid: 104,
          subject: "URGENT: Claim Prize Now",
          sender_name: "Lottery Bot",
          sender_email: "win@bad-promo.xyz",
          received_iso: "2026-12-09T04:00:00Z",
          display_date: "12/9/2026 4:00 AM",
          size: 12000,
          size_text: "11.7 KB",
          flags: 0,
          is_read: false,
          has_attachments: false,
          flag_status: 0,
        },
        {
          nid: 1402,
          store_id: "acct:acct-ms-1",
          folder_nid: 104,
          subject: "Fake Bank Alert",
          sender_name: "Security",
          sender_email: "alert@phish-domain.top",
          received_iso: "2026-12-09T02:10:00Z",
          display_date: "12/9/2026 2:10 AM",
          size: 9800,
          size_text: "9.6 KB",
          flags: 0,
          is_read: false,
          has_attachments: false,
          flag_status: 0,
        },
      ],
    },
    renderedMessages: {
      "acct:acct-ms-1:1001": {
        nid: 1001,
        subject: "Q4 Budget Proposal",
        sender_name: "Carol Designer",
        sender_email: "carol@example.org",
        from_display: "Carol Designer <carol@example.org>",
        avatar_initials: "CD",
        avatar_color: "#0078d4",
        to: "alice.tester@outlook.com",
        cc: "",
        received_iso: "2026-12-09T07:30:00Z",
        formatted_date: "Wed 12/9/2026 7:30 AM",
        safe_html: "<!doctype html><html><body><p>Hi Alice, please see the attached Q4 budget spreadsheet.</p></body></html>",
        html_body: "<!doctype html><html><body><p>Hi Alice, please see the attached Q4 budget spreadsheet.</p></body></html>",
        plain_text: "Hi Alice, please see the attached Q4 budget spreadsheet.",
        text_body: "Hi Alice, please see the attached Q4 budget spreadsheet.",
        external_images_blocked: 0,
        phishing_warning: null,
        is_read: false,
        attachments: [
          { index: 0, filename: "budget.xlsx", size: 42100, hidden: false },
        ],
        attachment_size_texts: ["41.1 KB"],
      },
      "acct:acct-ms-1:1002": {
        nid: 1002,
        subject: "Rust 1.90 Release Notes",
        sender_name: "Rust Team",
        sender_email: "news@rust-lang.org",
        from_display: "Rust Team <news@rust-lang.org>",
        avatar_initials: "RT",
        avatar_color: "#0b6a0b",
        to: "alice.tester@outlook.com",
        cc: "",
        received_iso: "2026-12-08T18:15:00Z",
        formatted_date: "Tue 12/8/2026 6:15 PM",
        safe_html: "<!doctype html><html><body><p>Welcome to Rust 1.90!</p></body></html>",
        html_body: "<!doctype html><html><body><p>Welcome to Rust 1.90!</p></body></html>",
        plain_text: "Welcome to Rust 1.90!",
        text_body: "Welcome to Rust 1.90!",
        external_images_blocked: 0,
        phishing_warning: null,
        is_read: true,
        attachments: [],
        attachment_size_texts: [],
      },
    },
    junkBundle: {
      lists: {
        protection_level: "low",
        trust_contacts: true,
        auto_add_emailed_to_safe: false,
        permanently_delete_junk: false,
        safe_senders: ["carol@example.org", "@rust-lang.org"],
        safe_recipients: ["announce@lists.example.org"],
        blocked_senders: ["spam@bad.example"],
        blocked_domains: ["bad-promo.xyz"],
        blocked_tlds: [".xyz", ".top"],
      },
      cleaner: {
        enabled: true,
        inbox_spam_check_enabled: true,
        inbox_use_keywords: true,
        auto_enforce_lists_enabled: false,
        auto_clean_junk_enabled: false,
        auto_clean_interval_mins: 15,
        disabled_account_ids: [],
        junk_rules: makeRuleSet(false),
        inbox_rules: makeRuleSet(true),
      },
      keywords: {
        keywords: [
          { phrase: "loan approval", weight: 100 },
          { phrase: "debt relief", weight: 100 },
        ],
      },
      keywords_path: "C:\\Users\\Dummy\\AppData\\Roaming\\OpenOutlook\\openoutlook-rust-junk-keywords.json",
      rule_catalog: RULE_CATALOG,
    },
    junkLog: [
      "2026-12-09 07:00:00 [INFO] Junk Cleaner initialized (2 rules active).",
      "2026-12-09 07:15:00 [CLEAN] Moved 1 message from Junk Email to Deleted Items.",
    ],
    contacts: [
      {
        contact_id: "c-1",
        account_id: "acct-ms-1",
        display_name: "Alice Tester",
        given_name: "Alice",
        surname: "Tester",
        company: "OpenOutlook QA",
        job_title: "Lead Engineer",
        emails: ["alice.tester@outlook.com"],
        phones: ["555-0100"],
        mobile_phone: "555-0100",
        business_phones: [],
        home_phones: [],
        notes: "Self test account",
        folder_id: "",
      },
      {
        contact_id: "c-2",
        account_id: "acct-ms-1",
        display_name: "Carol Designer",
        given_name: "Carol",
        surname: "Designer",
        company: "Studio West",
        job_title: "UX Lead",
        emails: ["carol@example.org"],
        phones: ["555-0101", "555-0199"],
        mobile_phone: "555-0101",
        business_phones: ["555-0199"],
        home_phones: [],
        notes: "",
        folder_id: "",
      },
      {
        contact_id: "c-3",
        account_id: "acct-ms-1",
        display_name: "Bob PhoneOnly",
        given_name: "Bob",
        surname: "PhoneOnly",
        company: "Field Ops",
        job_title: "Technician",
        emails: [],
        phones: ["555-0142"],
        mobile_phone: "555-0142",
        business_phones: [],
        home_phones: [],
        notes: "No email address stored",
        folder_id: "",
      },
    ],
    reminders: [
      {
        key: "acct-ms-1::rem-1",
        event_id: "rem-1",
        account_id: "acct-ms-1",
        account_email: "alice.tester@outlook.com",
        subject: "Quarterly Review",
        location: "Conf Room A",
        event_start_iso: "2026-12-09T09:00:00Z",
        event_start_unix: 1796806800,
        due_in_text: "5 minutes overdue",
        is_overdue: true,
        date_range_text: "9:00 AM – 10:00 AM",
      },
      {
        key: "acct-ms-1::rem-2",
        event_id: "rem-2",
        account_id: "acct-ms-1",
        account_email: "alice.tester@outlook.com",
        subject: "Call Dentist",
        location: "",
        event_start_iso: "2026-12-09T11:00:00Z",
        event_start_unix: 1796814000,
        due_in_text: "In 10 minutes",
        is_overdue: false,
        date_range_text: "11:00 AM – 11:30 AM",
      },
    ],
    nextFolderNid: 900,
    lastCachedFolderKey: "acct:acct-ms-1:101",
  };

  function getTabList(lists, tab) {
    if (tab === "safe_senders") return lists.safe_senders || [];
    if (tab === "safe_recipients") return lists.safe_recipients || [];
    if (tab === "blocked_senders") return [...(lists.blocked_senders || []), ...(lists.blocked_domains || []).map((d) => `@${d}`)];
    if (tab === "blocked_tlds") return lists.blocked_tlds || [];
    return [];
  }

  function arrangeMessages(rows, opts = {}) {
    const filter = opts?.filter || "all";
    let indexed = rows.map((r, i) => ({ r, i }));
    if (filter === "unread") {
      indexed = indexed.filter(({ r }) => !r.is_read);
    } else if (filter === "flagged") {
      indexed = indexed.filter(({ r }) => Number(r.flag_status || 0) === 2);
    }
    const dir = opts?.sort_dir === "asc" ? 1 : -1;
    const field = opts?.sort_field || "date";
    indexed.sort((a, b) => {
      let cmp = 0;
      if (field === "subject") cmp = (a.r.subject || "").localeCompare(b.r.subject || "");
      else if (field === "sender") cmp = (a.r.sender_name || "").localeCompare(b.r.sender_name || "");
      else if (field === "size") cmp = (a.r.size || 0) - (b.r.size || 0);
      else cmp = (a.r.received_iso || "").localeCompare(b.r.received_iso || "");
      return cmp * dir;
    });
    return {
      items: indexed.map(({ r, i }) => ({
        i,
        date_text: r.display_date || "",
        size_text: r.size_text || "",
        location: "Inbox",
      })),
      groups: indexed.length
        ? opts?.group_by_date === false
          ? []
          : [{ label: "Today", start: 0, count: indexed.length }]
        : [],
    };
  }

  async function mockInvoke(cmd, args = {}) {
    ipcLog.push({ cmd, args: JSON.parse(JSON.stringify(args || {})) });

    switch (cmd) {
      case "get_env_info":
        return {
          app_version: "0.1.26",
          build_revision: 51,
          build_timestamp: "2026-12-09 01:45 UTC",
          openpst_version: "0.1.26",
          os: "windows",
          arch: "x86_64",
          xdg_session_type: "win32",
        };
      case "get_ui_state":
        return { ...state.uiState };
      case "update_ui_state":
        Object.assign(state.uiState, args.patch || {});
        return { ...state.uiState };
      case "get_settings":
        return JSON.parse(JSON.stringify(state.settings));
      case "save_outlook_options":
        state.settings.options = JSON.parse(JSON.stringify(args.options || state.settings.options));
        state.settings.trust_center = JSON.parse(JSON.stringify(args.trustCenter || state.settings.trust_center));
        state.settings.confirm_permanent_delete = Boolean(args.confirmPermanentDelete);
        return JSON.parse(JSON.stringify(state.settings));
      case "import_original_openoutlook_options":
        return JSON.parse(JSON.stringify(state.settings));
      case "remove_trusted_sender":
        state.settings.trust_center.trusted_senders = state.settings.trust_center.trusted_senders.filter(
          (e) => e !== args.email
        );
        return JSON.parse(JSON.stringify(state.settings));
      case "remove_trusted_domain":
        state.settings.trust_center.trusted_domains = state.settings.trust_center.trusted_domains.filter(
          (d) => d !== args.domain
        );
        return JSON.parse(JSON.stringify(state.settings));
      case "get_gpu_info":
        return { supported: false, gpus: [], active_gpu: "Windows WebView2", dmabuf_disabled: false };
      case "get_oauth_config_status":
        return {
          microsoft_configured: true,
          google_configured: true,
          source: "headless-mock",
        };
      case "list_accounts":
        return JSON.parse(JSON.stringify(state.accounts));
      case "set_default_account":
        state.settings.default_account_id = args.accountId;
        return `Default account set to ${args.accountId}`;
      case "reorder_accounts": {
        const order = args.accountIds || [];
        state.accounts.sort((a, b) => order.indexOf(a.id) - order.indexOf(b.id));
        return JSON.parse(JSON.stringify(state.accounts));
      }
      case "set_account_sync_window": {
        const acct = state.accounts.find((a) => a.id === args.accountId);
        if (acct) acct.sync_months = args.months;
        return `Updated offline window to ${args.months} month(s).`;
      }
      case "mount_all_stores":
      case "list_mounted_stores":
        return JSON.parse(JSON.stringify(state.stores));
      case "list_data_files":
        return state.stores.map((s) => ({
          store_id: s.store_id,
          name: s.display_name,
          location: s.path,
          size_bytes: s.size_bytes,
          kind: s.kind,
          status: s.status,
          writable: s.writable,
          is_default: s.account_id === state.settings.default_account_id,
          can_enable_editing: s.can_enable_editing,
          account_id: s.account_id,
        }));
      case "set_pst_editable_mode": {
        const st = state.stores.find((s) => s.store_id === args.storeId);
        if (st) {
          st.writable = Boolean(args.allowEditing);
          st.status = st.writable ? "editable" : "read-only";
        }
        return `Updated editing mode for ${args.storeId}`;
      }
      case "repair_pst_store": {
        const st = state.stores.find((s) => s.store_id === args.storeId);
        return {
          store_name: st?.display_name || "Archive_2025.pst",
          check: { problems: 0 },
          verify: { blocks: 142, crc_errors: 0, problems: 0 },
          fix: args.apply ? { repaired: 0 } : null,
          check_text: "opst_check: 0 structural issues found.",
          verify_text: "opst_verify: 142 blocks verified, 0 CRC errors.",
        };
      }
      case "open_file_location":
        return `Opened folder for ${args.path}`;
      case "get_folder_orders":
        return {};
      case "get_arranged_messages": {
        const key = `${args.storeId}:${args.folderNid}`;
        state.lastCachedFolderKey = key;
        const rows = state.messagesByFolder[key] || [];
        return {
          rows: JSON.parse(JSON.stringify(rows)),
          arranged: arrangeMessages(rows, args.opts),
          junk_role: args.folderNid === 104 ? "junk" : args.folderNid === 101 ? "inbox" : null,
        };
      }
      case "rearrange_active_messages":
        return arrangeMessages(state.messagesByFolder[state.lastCachedFolderKey] || [], args.opts);
      case "search_arranged_messages": {
        const q = String(args.query || "").toLowerCase();
        const all = Object.values(state.messagesByFolder).flat();
        const hits = all.filter(
          (r) =>
            (r.subject || "").toLowerCase().includes(q) ||
            (r.sender_name || "").toLowerCase().includes(q) ||
            (r.sender_email || "").toLowerCase().includes(q)
        );
        return {
          rows: JSON.parse(JSON.stringify(hits)),
          arranged: arrangeMessages(hits, args.opts),
          junk_role: null,
        };
      }
      case "get_message_properties":
        return {
          nid: args.msgNid || 1001,
          subject: "Q4 Budget Proposal",
          store_name: "alice.tester@outlook.com",
          sender_name: "Carol Designer",
          sender_email: "carol@example.org",
          to: "alice.tester@outlook.com",
          cc: "",
          received_iso: "2026-12-09T07:30:00Z",
          sent_iso: "2026-12-09T07:29:00Z",
          size: 48200,
          importance: 1,
          message_class: "IPM.Note",
          internet_message_id: "<q4-budget@example.org>",
          transport_headers: "From: Carol Designer <carol@example.org>\r\nSubject: Q4 Budget Proposal\r\n",
        };
      case "check_pst_health":
        return {
          check: { problems: 0, refs_problems: 0, nids_problems: 0, tables_problems: 0, amap_problems: 0, folder_problems: 0 },
          verify: { blocks: 142, crc_errors: 0, problems: 0 },
          check_text: "opst_check: 0 structural issues found.",
          verify_text: "opst_verify: 142 blocks verified, 0 CRC errors.",
        };
      case "probe_secret_store":
        return { ok: true, backend: "Windows Credential Manager", detail: "Ready" };
      case "delete_messages":
        return { ok: true, message: `Deleted ${(args.msgNids || []).length} message(s).` };
      case "read_message": {
        const key = `${args.storeId}:${args.msgNid}`;
        return (
          JSON.parse(JSON.stringify(state.renderedMessages[key] || state.renderedMessages["acct:acct-ms-1:1001"]))
        );
      }
      case "set_message_state":
        return { ok: true };
      case "update_cached_message_state":
        return { ok: true };
      case "compute_neighbor_selection":
        return null;
      case "export_message_eml":
        return `Exported EML to ${args.destPath}`;
      case "save_attachment":
        return `Saved attachment to ${args.destPath}`;
      case "open_attachment":
        return "Opened attachment";
      case "open_external_url":
        return "Opened URL";
      case "transfer_messages":
      case "move_messages":
      case "move_message":
        return { ok: true, moved: (args.msgNids || [1]).length, message: "Transferred selected item(s)." };
      case "create_folder": {
        const nid = state.nextFolderNid++;
        const st = state.stores.find((s) => s.store_id === args.storeId);
        if (st) {
          st.folders.push({ info: { nid, name: args.name, unread_count: 0, total_count: 0 }, children: [] });
        }
        return { ok: true, nid, name: args.name, message: `Created folder "${args.name}".` };
      }
      case "get_junk_summary":
        return { safe_count: 3, blocked_count: 4, cleaner_enabled: true };
      case "get_junk_options":
        return JSON.parse(JSON.stringify(state.junkBundle));
      case "mutate_junk_options_list": {
        const req = args.req || {};
        const lists = JSON.parse(JSON.stringify(req.lists || state.junkBundle.lists));
        const tab = req.tab || "safe_senders";
        if (req.action === "add" && req.value) {
          const v = String(req.value).trim().toLowerCase();
          if (tab === "safe_senders" && !lists.safe_senders.includes(v)) lists.safe_senders.push(v);
          if (tab === "safe_recipients" && !lists.safe_recipients.includes(v)) lists.safe_recipients.push(v);
          if (tab === "blocked_senders" && !lists.blocked_senders.includes(v)) lists.blocked_senders.push(v);
          if (tab === "blocked_tlds" && !lists.blocked_tlds.includes(v)) lists.blocked_tlds.push(v);
        } else if (req.action === "remove" && Array.isArray(req.values)) {
          const rm = new Set(req.values);
          lists.safe_senders = (lists.safe_senders || []).filter((x) => !rm.has(x));
          lists.safe_recipients = (lists.safe_recipients || []).filter((x) => !rm.has(x));
          lists.blocked_senders = (lists.blocked_senders || []).filter((x) => !rm.has(x));
          lists.blocked_tlds = (lists.blocked_tlds || []).filter((x) => !rm.has(x));
        }
        return { entries: getTabList(lists, tab), lists };
      }
      case "save_junk_options":
        state.junkBundle.lists = JSON.parse(JSON.stringify(args.lists || state.junkBundle.lists));
        return "Saved Junk E-mail Options.";
      case "save_junk_cleaner_config":
        state.junkBundle.cleaner = JSON.parse(JSON.stringify(args.config || state.junkBundle.cleaner));
        return JSON.parse(JSON.stringify(state.junkBundle.cleaner));
      case "save_junk_keywords":
        state.junkBundle.keywords = JSON.parse(JSON.stringify(args.keywords || state.junkBundle.keywords));
        return `Saved ${(state.junkBundle.keywords.keywords || []).length} keyword(s).`;
      case "get_junk_cleaner_log":
        return [...state.junkLog];
      case "run_inbox_spam_check":
        return { enabled: true, hits: [] };
      case "preview_clean_junk":
        return {
          store_id: args.storeId || "acct:acct-ms-1",
          store_name: "alice.tester@outlook.com",
          scanned: 2,
          items: [
            { nid: 1401, sender: "win@bad-promo.xyz", subject: "URGENT: Claim Prize Now", reason: "Blocked TLD (.xyz)", received_iso: "2026-12-09T04:00:00Z" },
            { nid: 1402, sender: "alert@phish-domain.top", subject: "Fake Bank Alert", reason: "Blocked TLD (.top)", received_iso: "2026-12-09T02:10:00Z" },
          ],
        };
      case "execute_clean_junk":
        return { ok: true, message: `Cleaned ${(args.msgNids || []).length} junk message(s).` };
      case "list_calendars":
        return [
          { id: "cal-1", name: "Calendar", color: "#0078d4", is_default: true, can_edit: true },
          { id: "cal-2", name: "Team", color: "#0b6a0b", is_default: false, can_edit: true },
        ];
      case "fetch_calendar_events":
        return [
          {
            id: "ev-1",
            calendar_id: "cal-1",
            subject: "Weekly Standup",
            location: "Teams",
            start_iso: "2026-12-09T17:00:00Z",
            end_iso: "2026-12-09T17:30:00Z",
            is_all_day: false,
            show_as: "busy",
            reminder_minutes: 15,
            attendees: ["carol@example.org"],
            body_preview: "Sync up",
          },
        ];
      case "compute_calendar_view": {
        const anchor = args.anchorDate || "2026-12-09";
        const mkMini = (title) => ({
          title,
          year: 2026,
          month: 12,
          cells: Array.from({ length: 42 }, (_, idx) => ({
            date_key: `2026-12-${String((idx % 28) + 1).padStart(2, "0")}`,
            day: (idx % 28) + 1,
            in_month: idx >= 2 && idx < 33,
            is_today: idx === 10,
            in_range: idx >= 8 && idx <= 14,
            has_events: idx === 10,
          })),
        });
        return {
          view_mode: args.viewMode || "week",
          heading: "December 2026",
          anchor_date: anchor,
          fetch_start_iso: "2026-12-01T00:00:00Z",
          fetch_end_iso: "2026-12-31T23:59:59Z",
          work_start_hour: 8,
          work_end_hour: 17,
          days: [
            { date_key: "2026-12-09", dow_short: "Wed", day_num: 9, is_today: true, all_day_events: [], timed_events: [] },
          ],
          month_cells: [],
          mini_months: [mkMini("December 2026"), mkMini("January 2027")],
        };
      }
      case "list_contact_folders":
        return [{ account_id: "acct-ms-1", folder_id: "", name: "Contacts", is_default: true }];
      case "fetch_contacts":
        return JSON.parse(JSON.stringify(state.contacts));
      case "arrange_contacts_view": {
        const rows = state.contacts.map((c) => {
          const primary_email = (c.emails || [])[0] || "";
          const primary_phone = c.mobile_phone || (c.business_phones || [])[0] || "";
          return {
            contact: JSON.parse(JSON.stringify(c)),
            primary_email,
            primary_phone,
            subtitle: c.company || c.job_title || "",
            list_subtitle: primary_email || primary_phone || c.company || "",
            avatar_initials: (c.display_name || "?").split(" ").map((p) => p[0] || "").join("").slice(0, 2).toUpperCase(),
            avatar_color: "#0078d4",
            photo_key: `${c.account_id}:${c.contact_id}`,
          };
        });
        return { rows, alpha_jump: {} };
      }
      case "fetch_contact_photos_batch":
        return {};
      case "poll_reminders_now":
      case "get_reminders":
        return JSON.parse(JSON.stringify(state.reminders));
      case "get_reminders_view":
        return JSON.parse(JSON.stringify(state.reminders));
      case "snooze_reminders": {
        const ids = new Set((args.targets || []).map((t) => t.event_id));
        state.reminders = state.reminders.filter((r) => !ids.has(r.event_id));
        return JSON.parse(JSON.stringify(state.reminders));
      }
      case "dismiss_reminders": {
        const ids = new Set((args.targets || []).map((t) => t.event_id));
        state.reminders = state.reminders.filter((r) => !ids.has(r.event_id));
        return JSON.parse(JSON.stringify(state.reminders));
      }
      case "get_recipient_directory":
        return {
          account_label: "alice.tester@outlook.com",
          contacts: [
            { name: "Alice Tester", address: "alice.tester@outlook.com", shown: "Alice Tester <alice.tester@outlook.com>", initials: "AT", color: "#0078d4", source: "contact" },
            { name: "Carol Designer", address: "carol@example.org", shown: "Carol Designer <carol@example.org>", initials: "CD", color: "#0b6a0b", source: "contact" },
          ],
          recent: [],
        };
      case "suggest_recipient_input": {
        const q = String(args.rawInput ?? args.fieldValue ?? "").trim().toLowerCase();
        const all = [
          { name: "Alice Tester", address: "alice.tester@outlook.com", shown: "Alice Tester <alice.tester@outlook.com>", initials: "AT", avatar_color: "#0078d4", source: "contact" },
          { name: "Carol Designer", address: "carol@example.org", shown: "Carol Designer <carol@example.org>", initials: "CD", avatar_color: "#0b6a0b", source: "contact" },
        ];
        return {
          token: q,
          items: q ? all.filter((e) => e.shown.toLowerCase().includes(q)) : [],
        };
      }
      case "filter_recipient_book":
        return [
          { name: "Alice Tester", address: "alice.tester@outlook.com", shown: "Alice Tester <alice.tester@outlook.com>", initials: "AT", color: "#0078d4", source: "contact" },
          { name: "Carol Designer", address: "carol@example.org", shown: "Carol Designer <carol@example.org>", initials: "CD", color: "#0b6a0b", source: "contact" },
        ];
      case "edit_recipient_field":
        if (args.action === "accept") return `${args.value || args.address || ""}; `;
        if (args.action === "append") return (args.values || args.addresses || []).join("; ");
        return args.raw || args.fieldValue || "";
      case "check_recipient_names":
        return {
          to_resolved: args.to || "",
          cc_resolved: args.cc || "",
          bcc_resolved: args.bcc || "",
          ambiguous: [],
          unresolved: [],
          resolved_count: 1,
        };
      case "build_compose_table_html":
        return "<table border=\"1\"><tr><td>&nbsp;</td><td>&nbsp;</td></tr></table>";
      case "build_compose_signature_html":
        return "<div>--<br>Alice Tester</div>";
      case "preflight_compose_send":
        return { ok: true, missing_attachment_warning: false, error: null };
      case "save_compose_draft":
        return { ok: true, message: "Draft saved.", draft_nid: 5001 };
      case "send_compose_message":
        return { ok: true, message: "Message sent." };
      case "close_compose_window":
        return null;
      case "focus_calendar_date":
        return null;
      default:
        return null;
    }
  }

  window.__TAURI__ = {
    core: { invoke: mockInvoke },
    event: {
      listen: async (name, cb) => {
        if (!eventListeners.has(name)) eventListeners.set(name, []);
        eventListeners.get(name).push(cb);
        return () => {};
      },
      emit: async (name, payload) => {
        for (const cb of eventListeners.get(name) || []) cb({ payload });
      },
    },
    dialog: {
      open: async () => "C:\\DummyFiles\\picked.txt",
      save: async (opts) => `C:\\DummyFiles\\${opts?.defaultPath || "saved.eml"}`,
    },
    window: {
      getCurrentWindow: () => ({
        close: async () => {
          ipcLog.push({ cmd: "__window_close__", args: {} });
        },
        setTitle: async () => {},
        onDragDropEvent: async () => () => {},
      }),
    },
  };

  // Shared assertion helper for all headless suites
  window.__OO_RUN_SUITE = async function (suiteName, tests) {
    const results = [];
    for (const [name, fn] of tests) {
      const errStart = testErrors.length;
      try {
        await fn();
        const newErrs = testErrors.slice(errStart);
        if (newErrs.length > 0) {
          results.push({ name, ok: false, detail: `Console/Runtime errors: ${newErrs.join(" | ")}` });
        } else {
          results.push({ name, ok: true, detail: "" });
        }
      } catch (err) {
        results.push({ name, ok: false, detail: String(err && err.stack ? err.stack : err) });
      }
    }
    const passed = results.filter((r) => r.ok).length;
    const failed = results.length - passed;
    await fetch("/__harness/report", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        suite: suiteName,
        passed,
        failed,
        consoleErrors: testErrors,
        results,
      }),
    });
  };

  window.__OO_WAIT_FOR = async function (pred, timeoutMs = 8000, label = "condition") {
    const start = Date.now();
    while (Date.now() - start < timeoutMs) {
      try {
        const v = pred();
        if (v) return v;
      } catch (_) {}
      await new Promise((r) => setTimeout(r, 40));
    }
    const lbl = typeof label === "function" ? label() : label;
    throw new Error(`Timed out waiting for ${lbl} (${timeoutMs}ms)`);
  };

  window.__OO_ASSERT = function (cond, msg) {
    if (!cond) throw new Error(`Assertion failed: ${msg}`);
  };
})();
