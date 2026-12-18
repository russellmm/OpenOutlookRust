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
  window.__OO_SET_AUTH_EXPIRED = (accountId, reason) => {
    if (reason) state.authExpired[accountId] = String(reason);
    else delete state.authExpired[accountId];
  };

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
    { id: "SpamScore", name: "Microsoft rated as spam (SCL)", category: "Header", description: "Spam Confidence Level 5 or higher", default_junk_on: true, default_inbox_on: true },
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
      SpamScore: "delete_spam_score",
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
      folder_pane_mode: "normal",
      collapsed_stores: [],
      collapsed_folders: [],
      calendar_view: "week",
      people_view: "people",
    },
    appLogPath: "C:\\Users\\Dummy\\AppData\\Local\\OpenOutlook\\openoutlook-rust.log",
    authExpired: {},
    appLogEntries: [
      {
        ts: "2026-12-13 21:40:00",
        level: "info",
        source: "startup",
        message: "Startup Inbox refresh started (2 account(s)).",
      },
      {
        ts: "2026-12-13 21:40:01",
        level: "err",
        source: "startup",
        message: "Startup Inbox refresh failed for alice.work@gmail.com (112ms): Token refresh failed (HTTP 400): invalid_grant — sign-in expired; re-sign in via File → Account Information",
      },
    ],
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
        close_to_tray: false,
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
          display_sent: "12/9/2026 7:29 AM",
          to: "Alice Tester",
          cc: "Bob Lead",
          importance: 2,
          topic: "Q4 Budget Proposal",
          message_class: "IPM.Note",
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
          display_sent: "12/8/2026 6:14 PM",
          to: "Rust Users",
          cc: "",
          importance: 0,
          topic: "Rust 1.90 Release Notes",
          message_class: "IPM.Note",
          size: 19400,
          size_text: "18.9 KB",
          flags: 1, // read
          is_read: true,
          has_attachments: false,
          flag_status: 2,
        },
        {
          nid: 1003,
          store_id: "acct:acct-ms-1",
          folder_nid: 101,
          subject: "Weekly Design Review",
          sender_name: "Dave Lead",
          sender_email: "dave@example.org",
          received_iso: "2026-12-09T06:00:00Z",
          display_date: "12/9/2026 6:00 AM",
          size: 15200,
          size_text: "14.8 KB",
          flags: 0, // unread
          is_read: false,
          has_attachments: false,
          flag_status: 0,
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
        safe_html: "<!doctype html><html><head><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src http://oo-img.localhost; style-src 'unsafe-inline'; font-src 'none'; connect-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'none'; script-src 'none'\"></head><body><p>Hi Alice, please see the attached Q4 budget spreadsheet.</p><p><a id=\"budget-link\" href=\"https://example.org/q4-budget\"><span>View Q4 Plan</span></a> or <a id=\"budget-mailto\" href=\"mailto:carol@example.org\">Email Carol</a></p></body></html>",
        html_body: "<!doctype html><html><body><p>Hi Alice, please see the attached Q4 budget spreadsheet.</p></body></html>",
        plain_text: "Hi Alice, please see the attached Q4 budget spreadsheet.",
        text_body: "Hi Alice, please see the attached Q4 budget spreadsheet.",
        remote_loaded: false,
        stats: { remote_images_blocked: 2, inline_images_resolved: 0, remote_images_loaded: 0, phishing_warning: null },
        external_images_blocked: 2,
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
        // Same CSP head the backend's oo-html sanitizer emits.
        safe_html: "<!doctype html><html><head><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src http://oo-img.localhost; style-src 'unsafe-inline'; font-src 'none'; connect-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'none'; script-src 'none'\"></head><body><p>Welcome to Rust 1.90!</p><p><a id=\"rel-notes\" style=\"display:inline-block;padding:13px 35px\" href=\"https://blog.rust-lang.org/releases/1.90\"><span>Read the notes</span></a> or <a id=\"mail-team\" href=\"mailto:news@rust-lang.org\">mail us</a></p></body></html>",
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
    nextMsgNid: 6000,
    nextPstIdx: 1,
    events: [
      {
        account_id: "acct-ms-1",
        event_id: "ev-1",
        calendar_id: "cal-1",
        subject: "Weekly Standup",
        location: "Teams",
        start_iso: "2026-12-09T17:00:00Z",
        end_iso: "2026-12-09T17:30:00Z",
        is_all_day: false,
        show_as: "busy",
        is_reminder_on: true,
        reminder_minutes_before_start: 15,
        attendees: [{ name: "Carol", address: "carol@example.org" }],
        body_preview: "Sync up",
        body_text: "Sync up",
      },
    ],
    lastCachedFolderKey: "acct:acct-ms-1:101",
    oauthConfig: {
      microsoft_client_id: "00000000-mock-ms-client",
      microsoft_tenant: "common",
      google_client_id: "mock-google-client.apps.googleusercontent.com",
      google_has_secret: true,
      config_path: "C:\\Users\\Dummy\\AppData\\Roaming\\OpenOutlook\\openoutlook-rust-oauth.json",
    },
    activeStoreId: "acct:acct-ms-1",
    lastArrangedOrder: [],
    folderOrders: {},
    spamExceptions: [],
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
      else if (field === "to" || field === "cc" || field === "message_class") cmp = (a.r[field] || "").localeCompare(b.r[field] || "");
      else if (field === "conversation") cmp = (a.r.topic || "").localeCompare(b.r.topic || "");
      else if (field === "importance") cmp = (a.r.importance ?? 1) - (b.r.importance ?? 1);
      else if (field === "sent") cmp = (a.r.display_sent || "").localeCompare(b.r.display_sent || "");
      else cmp = (a.r.received_iso || "").localeCompare(b.r.received_iso || "");
      return cmp * dir;
    });
    return {
      items: indexed.map(({ r, i }) => ({
        i,
        date_text: r.display_date || "",
        sent_text: r.display_sent || "",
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

  function rememberOrder(rows, arranged) {
    state.lastArrangedOrder = arranged.items.map((it) => [rows[it.i].store_id, rows[it.i].nid]);
    return arranged;
  }

  async function mockInvoke(cmd, args = {}) {
    ipcLog.push({ cmd, args: JSON.parse(JSON.stringify(args || {})) });

    switch (cmd) {
      case "get_env_info":
        // Exactly what the Windows backend sends (commands/settings.rs): the
        // revision is a string and the Linux-only fields are null.
        return {
          app_version: "0.1.43",
          build_revision: "68",
          build_timestamp: "2026-12-13 23:10 UTC",
          os: "windows",
          arch: "x86_64",
          openpst_version: "0.1.43",
          image_scheme_origin: "http://oo-img.localhost",
          xdg_session_type: null,
          wayland_display: null,
          webkit_disable_dmabuf: null,
          second_instance_count: 0,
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
        // Must match sync_engine::OAuthConfigStatus exactly.
        return { ...state.oauthConfig };
      case "list_accounts":
        return JSON.parse(JSON.stringify(state.accounts));
      case "get_account_auth_states":
        return Object.entries(state.authExpired).map(([account_id, error]) => ({
          account_id,
          auth_expired: true,
          error,
        }));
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
      case "get_arranged_messages": {
        const key = `${args.storeId}:${args.folderNid}`;
        state.lastCachedFolderKey = key;
        const rows = state.messagesByFolder[key] || [];
        return {
          rows: JSON.parse(JSON.stringify(rows)),
          arranged: rememberOrder(rows, arrangeMessages(rows, args.opts)),
          junk_role: args.folderNid === 104 ? "junk" : args.folderNid === 101 ? "inbox" : null,
        };
      }
      case "rearrange_active_messages": {
        const rows = state.messagesByFolder[state.lastCachedFolderKey] || [];
        return rememberOrder(rows, arrangeMessages(rows, args.opts));
      }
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
          arranged: rememberOrder(hits, arrangeMessages(hits, args.opts)),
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
          sent_iso: null, // Option<String> in MessagePropertiesDto: drafts have no sent time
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
      case "get_app_log": {
        const lim = Number(args.limit) || 300;
        return {
          path: state.appLogPath,
          entries: state.appLogEntries.slice(-lim),
        };
      }
      case "clear_app_log":
        state.appLogEntries = [];
        return null;
      case "open_app_log_folder":
        return "Opened log folder C:\\Users\\Dummy\\AppData\\Local\\OpenOutlook";
      case "create_new_pst": {
        const idx = state.nextPstIdx++;
        const dest = args.destPath || `C:\\DummyArchives\\NewArchive_${idx}.pst`;
        const name = args.displayName || dest.split("\\").pop() || `NewArchive_${idx}.pst`;
        const storeId = `pst:${dest}`;
        const rootNid = 400 + idx * 10;
        state.stores.push({
          store_id: storeId,
          display_name: name,
          kind: "pst",
          writable: true,
          account_id: null,
          ipm_root: rootNid,
          path: dest,
          size_bytes: 271360,
          status: "editable",
          can_enable_editing: true,
          folders: [
            { info: { nid: rootNid + 1, name: "Inbox", unread_count: 0, total_count: 0 }, children: [] },
            { info: { nid: rootNid + 2, name: "Deleted Items", unread_count: 0, total_count: 0 }, children: [] },
          ],
        });
        state.messagesByFolder[`${storeId}:${rootNid + 1}`] = [];
        return { store_id: storeId, display_name: name, path: dest };
      }
      case "sync_account":
        return { email: "alice.tester@outlook.com", imported: 1, updated: 0, detail: "Up to date" };
      case "rename_folder": {
        const st = state.stores.find((s) => s.store_id === args.storeId);
        const renameWalk = (nodes) => {
          for (const n of nodes || []) {
            if (n.info.nid === args.folderNid) { n.info.name = args.newName; return true; }
            if (renameWalk(n.children)) return true;
          }
          return false;
        };
        if (st) renameWalk(st.folders);
        return { ok: true, message: `Renamed folder to "${args.newName}".` };
      }
      case "delete_folder": {
        const st = state.stores.find((s) => s.store_id === args.storeId);
        const delWalk = (nodes) => {
          for (let i = 0; i < (nodes || []).length; i++) {
            if (nodes[i].info.nid === args.folderNid) { nodes.splice(i, 1); return true; }
            if (delWalk(nodes[i].children)) return true;
          }
          return false;
        };
        if (st) delWalk(st.folders);
        return { ok: true, message: "Deleted folder." };
      }
      case "empty_deleted_items": {
        const key = `${args.storeId}:${args.folderNid}`;
        state.messagesByFolder[key] = [];
        return { ok: true, message: "Emptied Deleted Items." };
      }
      case "delete_messages": {
        const nids = new Set(args.msgNids || []);
        for (const [k, list] of Object.entries(state.messagesByFolder)) {
          if (!k.startsWith(`${args.storeId}:`)) continue;
          const delKey = `${args.storeId}:105`;
          const kept = [];
          for (const r of list) {
            if (nids.has(r.nid)) {
              if (!args.permanent && k !== delKey) {
                if (!state.messagesByFolder[delKey]) state.messagesByFolder[delKey] = [];
                state.messagesByFolder[delKey].push({ ...r, folder_nid: 105 });
              }
            } else {
              kept.push(r);
            }
          }
          state.messagesByFolder[k] = kept;
        }
        return { ok: true, message: `Deleted ${(args.msgNids || []).length} message(s).` };
      }
      case "read_message": {
        const key = `${args.storeId}:${args.msgNid}`;
        let rendered = state.renderedMessages[key];
        if (!rendered) {
          // Derive a render from the message's own row; never show another message's content.
          const row = Object.values(state.messagesByFolder).flat().find((r) => r.nid === args.msgNid && r.store_id === args.storeId)
            || Object.values(state.messagesByFolder).flat().find((r) => r.nid === args.msgNid);
          if (!row) throw new Error(`read_message: no message ${key}`);
          const body = `<p>${row.subject} (body)</p>`;
          rendered = {
            nid: row.nid, subject: row.subject, sender_name: row.sender_name, sender_email: row.sender_email,
            from_display: `${row.sender_name} <${row.sender_email}>`,
            avatar_initials: (row.sender_name || "?").split(" ").map((p) => p[0] || "").join("").slice(0, 2).toUpperCase(),
            avatar_color: "#5c2d91", to: "alice.tester@outlook.com", cc: "", received_iso: row.received_iso,
            formatted_date: row.display_date, safe_html: `<!doctype html><html><body>${body}</body></html>`,
            html_body: `<!doctype html><html><body>${body}</body></html>`, plain_text: `${row.subject} (body)`,
            text_body: `${row.subject} (body)`, external_images_blocked: 0, phishing_warning: null,
            is_read: row.is_read, attachments: [], attachment_size_texts: [],
          };
        }
        const base = JSON.parse(JSON.stringify(rendered));
        const trusted = (state.settings.trust_center.trusted_senders || []).includes(base.sender_email);
        if (args.loadExternal || trusted) {
          base.remote_loaded = true;
          base.external_images_blocked = 0;
          if (base.stats) {
            base.stats.remote_images_loaded = base.stats.remote_images_blocked || 0;
            base.stats.remote_images_blocked = 0;
          }
        }
        return base;
      }
      case "trust_sender":
        if (args.email && !state.settings.trust_center.trusted_senders.includes(args.email)) {
          state.settings.trust_center.trusted_senders.push(args.email);
        }
        return `Trusted sender ${args.email}`;
      case "trust_domain":
        if (args.domain) state.settings.trust_center.trusted_domains.push(args.domain);
        return `Trusted domain for ${args.domain}`;
      case "mark_sender_safe":
      case "mark_sender_blocked":
        return `Updated sender list for ${args.email}`;
      case "junk_action_message": {
        const nids = new Set(args.msgNids || []);
        const destF = args.action === "not_junk" ? 101 : args.action === "block_sender" ? 104 : null;
        if (destF !== null) {
          const destKey = `${args.storeId}:${destF}`;
          if (!state.messagesByFolder[destKey]) state.messagesByFolder[destKey] = [];
          for (const [k, list] of Object.entries(state.messagesByFolder)) {
            if (!k.startsWith(`${args.storeId}:`) || k === destKey) continue;
            const kept = [];
            for (const r of list) {
              if (nids.has(r.nid)) {
                state.messagesByFolder[destKey].push({ ...r, folder_nid: destF });
              } else {
                kept.push(r);
              }
            }
            state.messagesByFolder[k] = kept;
          }
        }
        return { ok: true, message: `Applied ${args.action} to ${(args.msgNids || []).length} message(s).` };
      }
      case "scan_folder_junk":
        return { scanned: 2, flagged: 1, hits: [{ nid: 1401, verdict: { summary: "Blocked TLD (.xyz)" } }] };
      case "set_message_state": {
        const nids = new Set(args.msgNids || []);
        for (const [k, list] of Object.entries(state.messagesByFolder)) {
          if (!k.startsWith(`${args.storeId}:`)) continue;
          for (const r of list) {
            if (nids.has(r.nid)) {
              if (typeof args.read === "boolean") {
                r.is_read = args.read;
                r.flags = args.read ? (r.flags | 1) : (r.flags & ~1);
              }
              if (typeof args.flag === "number") {
                r.flag_status = args.flag;
              }
            }
          }
        }
        return { ok: true, message: "Updated message state." };
      }
      case "update_cached_message_state":
        return { ok: true };
      case "compute_neighbor_selection": {
        // Port of oo_domain::message_view::compute_neighbor_after_removal over the last arranged order.
        const order = state.lastArrangedOrder;
        const removed = new Set(args.removedNids || []);
        const rsid = args.removedStoreId;
        let anchor = -1;
        if (args.activeStoreId != null && args.activeMsgNid != null) {
          anchor = order.findIndex(([sid, nid]) => nid === args.activeMsgNid && sid === args.activeStoreId);
        }
        if (anchor < 0) anchor = order.findIndex(([sid, nid]) => removed.has(nid) && sid === rsid);
        if (anchor < 0) return null;
        const keep = ([sid, nid]) => !removed.has(nid) || sid !== rsid;
        const after = order.slice(anchor + 1).find(keep);
        const before = order.slice(0, anchor).reverse().find(keep);
        const hit = after || before;
        return hit ? { store_id: hit[0], nid: hit[1] } : null;
      }
      case "export_message_eml":
        return `Exported EML to ${args.destPath}`;
      case "save_attachment":
        return `Saved attachment to ${args.destPath}`;
      case "open_attachment":
        return "Opened attachment";
      case "open_external_url":
        return "Opened URL";
      case "open_compose_window":
      case "open_message_window":
        return null;
      case "transfer_messages":
      case "move_messages": {
        const srcStore = args.srcStoreId || args.storeId;
        const dstStore = args.destStoreId || srcStore;
        const dstFolder = args.destFolderNid;
        const isCopy = Boolean(args.isCopy);
        const nids = new Set(args.msgNids || []);
        const destKey = `${dstStore}:${dstFolder}`;
        if (!state.messagesByFolder[destKey]) state.messagesByFolder[destKey] = [];
        let movedCount = 0;
        for (const [k, list] of Object.entries(state.messagesByFolder)) {
          if (!k.startsWith(`${srcStore}:`) || k === destKey) continue;
          const kept = [];
          for (const r of list) {
            if (nids.has(r.nid)) {
              movedCount++;
              const newNid = isCopy || dstStore !== srcStore ? state.nextMsgNid++ : r.nid;
              const clone = { ...r, nid: newNid, store_id: dstStore, folder_nid: dstFolder };
              state.messagesByFolder[destKey].push(clone);
              const srcRend = state.renderedMessages[`${srcStore}:${r.nid}`];
              if (srcRend) {
                state.renderedMessages[`${dstStore}:${newNid}`] = { ...JSON.parse(JSON.stringify(srcRend)), nid: newNid };
              }
              if (isCopy) kept.push(r);
            } else {
              kept.push(r);
            }
          }
          state.messagesByFolder[k] = kept;
        }
        return { ok: true, moved: movedCount, message: `${isCopy ? "Copied" : "Moved"} ${movedCount || nids.size} item(s).` };
      }
      case "create_folder": {
        const nid = state.nextFolderNid++;
        const st = state.stores.find((s) => s.store_id === args.storeId);
        const node = { info: { nid, name: args.name, unread_count: 0, total_count: 0 }, children: [] };
        if (st) {
          let inserted = false;
          if (args.parentNid) {
            const addUnder = (nodes) => {
              for (const n of nodes || []) {
                if (n.info.nid === args.parentNid) { n.children.push(node); return true; }
                if (addUnder(n.children)) return true;
              }
              return false;
            };
            inserted = addUnder(st.folders);
          }
          if (!inserted) st.folders.push(node);
        }
        state.messagesByFolder[`${args.storeId}:${nid}`] = [];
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
      case "add_junk_keywords": {
        // Mirrors commands::junk::add_junk_keywords: lowercase, skip blanks and duplicates.
        const kws = state.junkBundle.keywords.keywords || (state.junkBundle.keywords.keywords = []);
        let added = 0;
        for (const raw of args.phrases || []) {
          const p = String(raw).trim().toLowerCase();
          if (!p || kws.some((k) => k.phrase.toLowerCase() === p)) continue;
          kws.push({ phrase: p, weight: 35 });
          added++;
        }
        const message = added === 0 ? "Those junk keywords are already on the list." : added === 1 ? "Added 1 junk keyword." : `Added ${added} junk keywords.`;
        return { added, total: kws.length, message };
      }
      case "get_junk_cleaner_log":
        return [...state.junkLog];
      case "run_inbox_spam_check": {
        const role = args.folderNid === 104 ? "junk" : "inbox";
        if (role === "junk") {
          const rows = state.messagesByFolder[`${args.storeId}:${args.folderNid}`] || [];
          return {
            enabled: true,
            hits: rows.map((r) => ({ nid: r.nid, reason: "Blocked TLD (.xyz/.top)" })),
          };
        }
        return { enabled: true, hits: [] };
      }
      case "preview_clean_junk":
        return {
          store_id: args.storeId || "acct:acct-ms-1",
          store_name: "alice.tester@outlook.com",
          scanned: 2,
          items: [
            { nid: 1401, sender: "win@bad-promo.xyz", subject: "URGENT: Claim Prize Now", reason: "Blocked TLD (.xyz)", received_iso: "2026-12-09T04:00:00Z" },
            { nid: 1402, sender: "alert@phish-domain.top", subject: "Fake Bank Alert", reason: "Blocked TLD (.top)", received_iso: null },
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
      case "get_calendar_events":
        return JSON.parse(JSON.stringify(state.events));
      case "step_calendar_view_dates":
        return { anchor_date: args.anchorDate || "2026-12-09", mini_base_month: "2026-12-01" };
      case "shift_calendar_mini_month":
        return "2027-01-01";
      case "format_calendar_event_for_editor":
        return { start_date: "2026-12-09", start_time: "17:00", end_date: "2026-12-09", end_time: "17:30" };
      case "save_calendar_event_form": {
        const form = args.form || args.input || {};
        const ev = {
          account_id: args.accountId || "acct-ms-1",
          event_id: args.eventId || `ev-${state.nextMsgNid++}`,
          calendar_id: args.calendarId || "cal-1",
          subject: form.subject || "New Event",
          location: form.location || "",
          start_iso: "2026-12-09T19:00:00Z",
          end_iso: "2026-12-09T19:30:00Z",
          is_all_day: Boolean(form.is_all_day),
          show_as: form.show_as || "busy",
          is_reminder_on: true,
          reminder_minutes_before_start: 15,
          attendees: [],
          body_preview: form.notes || "",
          body_text: form.notes || "",
        };
        const idx = state.events.findIndex((e) => e.event_id === ev.event_id);
        if (idx >= 0) state.events[idx] = ev;
        else state.events.push(ev);
        return ev;
      }
      case "delete_calendar_event":
        state.events = state.events.filter((e) => e.event_id !== args.eventId);
        return "Deleted event";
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
      case "get_contacts":
        return JSON.parse(JSON.stringify(state.contacts));
      case "save_contact": {
        const inp = args.input || {};
        const ct = {
          account_id: args.accountId || "acct-ms-1",
          contact_id: args.contactId || `ct-${state.nextMsgNid++}`,
          display_name: inp.display_name || `${inp.given_name || ""} ${inp.surname || ""}`.trim() || "New Contact",
          given_name: inp.given_name || "",
          surname: inp.surname || "",
          company: inp.company_name || "",
          job_title: inp.job_title || "",
          emails: inp.emails || [],
          mobile_phone: inp.mobile_phone || "",
          business_phones: inp.business_phones || [],
          home_phones: inp.home_phones || [],
          notes: inp.personal_notes || "",
        };
        const idx = state.contacts.findIndex((c) => c.contact_id === ct.contact_id);
        if (idx >= 0) state.contacts[idx] = ct;
        else state.contacts.push(ct);
        return ct;
      }
      case "delete_contact":
        state.contacts = state.contacts.filter((c) => c.contact_id !== args.contactId);
        return "Deleted contact";
      case "upload_contact_photo":
        return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEklEQVR42mP8z8DwHwyZGBgAAA8BAQ/uV2nSAAAAAElFTkSuQmCC";
      case "arrange_contacts_view": {
        const q = String(args.opts?.query || "").trim().toLowerCase();
        const filtered = state.contacts.filter((c) =>
          !q ||
          (c.display_name || "").toLowerCase().includes(q) ||
          (c.company || "").toLowerCase().includes(q) ||
          (c.emails || []).some((e) => e.toLowerCase().includes(q))
        );
        const rows = filtered.map((c) => {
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
      case "check_recipient_names": {
        // Must match commands::compose::CheckAllNamesDto { to/cc/bcc: oo_domain::CheckNamesResult, totals }.
        const resolve = (raw) => {
          const parts = String(raw || "").split(/[;,]/).map((p) => p.trim()).filter(Boolean);
          const isEmail = (p) => /^[^@\s<>]+@[^@\s<>]+\.[^@\s<>]+$/.test(p.replace(/^.*<|>$/g, ""));
          return {
            resolved_text: parts.join("; "),
            resolved_count: parts.filter(isEmail).length,
            unresolved: parts.filter((p) => !isEmail(p)).map((p) => ({ token: p, reason: "No match in contacts or recent recipients", candidates: [] })),
          };
        };
        const to = resolve(args.to), cc = resolve(args.cc), bcc = resolve(args.bcc);
        return {
          to, cc, bcc,
          total_resolved: to.resolved_count + cc.resolved_count + bcc.resolved_count,
          total_unresolved: to.unresolved.length + cc.unresolved.length + bcc.unresolved.length,
        };
      }
      case "load_reply_forward_data": {
        const isFwd = args.mode === "forward";
        const isAll = args.mode === "reply_all";
        return {
          to: isFwd ? "" : "carol@example.org",
          cc: isAll ? "team@example.org" : "",
          bcc: "",
          subject: isFwd ? "Fwd: Q4 Budget Proposal" : "Re: Q4 Budget Proposal",
          html: "<hr><p><b>From:</b> Carol Designer &lt;carol@example.org&gt;</p><p>Hi Alice, please see the attached Q4 budget spreadsheet.</p><img src=\"http://oo-img.localhost/proxy-1\" data-oo-remote-src=\"https://cdn.example.org/banner.png\">",
          in_reply_to: "<q4-budget@example.org>",
          references: "<q4-budget@example.org>",
          attachments: isFwd
            ? [{ id: "att-fwd-0", filename: "budget.xlsx", size_bytes: 42100, mime_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", base64_data: "UEsDBAo=", source_store_id: "acct:acct-ms-1", source_msg_nid: 1001, source_att_index: 0 }]
            : [],
        };
      }
      case "inspect_attach_file":
        return { name: "report.pdf", size: 14200, mime_type: "application/pdf", path: args.path || "C:\\DummyFiles\\report.pdf" };
      case "convert_compose_body":
        return args.toPlain ? "Plain body text" : "<div>Plain body text</div>";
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
      case "add_word_to_custom_dictionary": {
        if (!state.customDict) state.customDict = new Set();
        const w = String(args.word || "").trim().toLowerCase();
        if (w) state.customDict.add(w);
        return true;
      }
      case "check_compose_spelling": {
        if (!state.customDict) state.customDict = new Set();
        const knownMisspelled = {
          checkk: ["check", "checks"],
          mispelled: ["misspelled"],
          foobazqux: [],
        };
        const issues = [];
        for (const seg of args.segments || []) {
          const text = String(seg.text || "");
          const re = /[A-Za-z']+/g;
          let prev = null;
          let m;
          while ((m = re.exec(text)) !== null) {
            const word = m[0];
            const lower = word.toLowerCase();
            const start = m.index;
            const end = start + word.length;
            if (prev && prev.lower === lower && /^[ \t]+$/.test(text.slice(prev.end, start))) {
              issues.push({
                segment_id: seg.segment_id,
                field: seg.field,
                kind: "repeated_word",
                word,
                start_utf16: start,
                end_utf16: end,
                context: text,
                suggestions: [],
              });
            } else if (Object.prototype.hasOwnProperty.call(knownMisspelled, lower) && !state.customDict.has(lower)) {
              issues.push({
                segment_id: seg.segment_id,
                field: seg.field,
                kind: "misspelling",
                word,
                start_utf16: start,
                end_utf16: end,
                context: text,
                suggestions: knownMisspelled[lower],
              });
            }
            prev = { lower, end };
          }
        }
        return { issues, dictionary_available: true, language: "en-US" };
      }
      case "close_compose_window":
        return null;
      case "focus_calendar_date":
        return null;

      // ---------- Accounts & data files ----------
      case "save_oauth_config":
        state.oauthConfig = {
          microsoft_client_id: args.microsoftClientId || "",
          microsoft_tenant: args.microsoftTenant || "common",
          google_client_id: args.googleClientId || "",
          google_has_secret: Boolean(args.googleClientSecret),
          config_path: state.oauthConfig.config_path,
        };
        return { ...state.oauthConfig };
      case "start_oauth_signin": {
        const provider = args.provider === "google" ? "google" : "microsoft";
        const email = args.emailHint || (provider === "google" ? "new.user@gmail.com" : "new.user@outlook.com");
        const existing = state.accounts.find((a) => a.email.toLowerCase() === email.toLowerCase() && a.provider === provider);
        if (existing) {
          delete state.authExpired[existing.id];
          return {
            id: existing.id,
            display_name: existing.display_name || email,
            email: existing.email,
            provider: existing.provider,
            pst_path: null,
            read_only: false,
            enabled: true,
            sync_months: existing.sync_months || 12,
            auto_check_minutes: 3,
          };
        }
        const id = `acct-${provider === "google" ? "gg" : "ms"}-${state.nextPstIdx++ + 10}`;
        const acct = { id, provider, email, display_name: email, sync_months: 12 };
        state.accounts.push(acct);
        const root = 500 + state.nextPstIdx * 10;
        state.stores.push({
          store_id: `acct:${id}`, display_name: email, kind: "account", writable: true, account_id: id,
          ipm_root: root, path: `C:\\DummyMirrors\\${email.replace(/[@.]/g, "_")}.pst`, size_bytes: 271360,
          status: "up to date", can_enable_editing: false,
          folders: [{ info: { nid: root + 1, name: "Inbox", unread_count: 0, total_count: 0 }, children: [] }],
        });
        return { id, display_name: email, email, provider, pst_path: null, read_only: false, enabled: true, sync_months: 12, auto_check_minutes: 3 };
      }
      case "remove_account": {
        state.accounts = state.accounts.filter((a) => a.id !== args.accountId);
        state.stores = state.stores.filter((s) => s.account_id !== args.accountId);
        return `Removed account ${args.accountId}.`;
      }
      case "open_account_mirror": {
        const st = state.stores.find((s) => s.account_id === args.accountId);
        if (!st) throw new Error(`No mirror for account ${args.accountId}`);
        return storeSummary(st);
      }
      case "open_pst_by_path":
      case "open_pst_readonly": {
        const path = String(args.path || "");
        if (!path.toLowerCase().endsWith(".pst")) throw new Error(`Not a PST file: ${path}`);
        let st = state.stores.find((s) => s.path === path);
        if (!st) {
          const root = 600 + state.nextPstIdx++ * 10;
          st = {
            store_id: `pst:${path}`, display_name: path.split("\\").pop(), kind: "pst",
            writable: cmd === "open_pst_by_path", account_id: null, ipm_root: root, path, size_bytes: 271360,
            status: cmd === "open_pst_by_path" ? "editable" : "read-only", can_enable_editing: true,
            folders: [{ info: { nid: root + 1, name: "Inbox", unread_count: 0, total_count: 0 }, children: [] }],
          };
          state.stores.push(st);
          state.messagesByFolder[`${st.store_id}:${root + 1}`] = [];
        }
        return storeSummary(st);
      }
      case "create_sample_pst": {
        const path = "C:\\DummyArchives\\Sample.pst";
        let st = state.stores.find((s) => s.path === path);
        if (!st) {
          st = {
            store_id: `pst:${path}`, display_name: "Sample.pst", kind: "pst", writable: true, account_id: null,
            ipm_root: 700, path, size_bytes: 271360, status: "editable", can_enable_editing: true, is_sample: true,
            folders: [{ info: { nid: 701, name: "Inbox", unread_count: 0, total_count: 0 }, children: [] }],
          };
          state.stores.push(st);
          state.messagesByFolder[`${st.store_id}:701`] = [];
        }
        return storeSummary(st);
      }
      case "detach_store": {
        const before = state.stores.length;
        state.stores = state.stores.filter((s) => s.store_id !== args.storeId);
        if (state.stores.length === before) throw new Error(`Unknown store ${args.storeId}`);
        return `Closed ${args.storeId}.`;
      }
      case "set_active_store":
        state.activeStoreId = args.storeId;
        return null;
      case "reorder_stores": {
        const order = args.storeIds || [];
        state.stores.sort((a, b) => order.indexOf(a.store_id) - order.indexOf(b.store_id));
        return JSON.parse(JSON.stringify(state.stores));
      }

      // ---------- Mail ----------
      case "get_messages": {
        const rows = state.messagesByFolder[`${args.storeId}:${args.folderNid}`] || [];
        return rows.map((r) => ({
          nid: r.nid, flags: r.flags, is_read: r.is_read, is_unsent: false, sent: 0, sent_iso: r.received_iso,
          received: 0, received_iso: r.received_iso, size: r.size, importance: 1, has_attachments: r.has_attachments,
          subject: r.subject, sender: r.sender_name, to: "", cc: "", topic: r.subject, message_class: "IPM.Note",
          flag_status: r.flag_status,
        }));
      }
      case "load_more_folder_messages":
        return { ok: true, simulated: false, message: "No older messages on the server." };
      case "get_folder_properties": {
        const st = state.stores.find((s) => s.store_id === args.storeId);
        let found = null;
        const walk = (nodes) => { for (const n of nodes || []) { if (n.info.nid === args.folderNid) found = n; else walk(n.children); } };
        if (st) walk(st.folders);
        if (!found) throw new Error(`Unknown folder ${args.folderNid}`);
        return {
          nid: found.info.nid, store_name: st.display_name, store_kind: st.kind, writable: st.writable,
          name: found.info.name, content_count: found.info.total_count, unread_count: found.info.unread_count,
          has_subfolders: (found.children || []).length > 0, total_bytes: 48200,
        };
      }
      case "reorder_child_folders":
        state.folderOrders[args.parentKey] = [...(args.childKeys || [])];
        return JSON.parse(JSON.stringify(state.folderOrders));
      case "load_draft_for_compose":
        return {
          nid: args.msgNid ?? null, to: "carol@example.org", cc: "", bcc: "", subject: "Draft: Budget follow-up",
          html: "<div>Draft body</div>", in_reply_to: null, references: null, server_draft_id: null, attachments: [],
        };

      // ---------- Junk ----------
      case "export_junk_list_txt":
        return `Exported ${getTabList(state.junkBundle.lists, args.listKind).length} entries to ${args.destPath}.`;
      case "import_junk_list_txt":
        return `Imported 0 entries from ${args.path}.`;
      case "import_legacy_cleaner_config":
        return `Imported legacy cleaner settings from ${args.path}.`;
      case "import_original_openoutlook_junk":
        return "Imported junk settings from original OpenOutlook.";
      case "import_ost_junk_lists":
        return `Imported junk lists from ${args.path}.`;
      case "open_junk_keywords_file":
        return state.junkBundle.keywords_path;
      case "record_spam_check_exception":
        state.spamExceptions.push({ storeId: args.storeId, msgNid: args.msgNid, isException: args.isException });
        return null;

      // ---------- Compose / calendar / app ----------
      case "remove_recent_recipient":
        return true;
      case "iso_to_calendar_date_key":
        return typeof args.iso === "string" && args.iso.length >= 10 ? args.iso.slice(0, 10) : null;
      case "open_reminders_window":
        return null;
      case "exit_app":
        return null;

      default: {
        // Strict: an unmocked command is a harness gap, never a silent success.
        const msg = `UNMOCKED Tauri command invoked: ${cmd}(${JSON.stringify(args || {})})`;
        testErrors.push(msg);
        throw new Error(msg);
      }
    }
  }

  function storeSummary(st) {
    return {
      store_id: st.store_id, path: st.path, display_name: st.display_name, writable: st.writable,
      is_sample: Boolean(st.is_sample), account_id: st.account_id, journal_pending: false, ipm_root: st.ipm_root,
    };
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
      confirm: async (msg) => window.confirm(msg),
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
  // Fire a backend -> UI event exactly as Tauri's emit() would deliver it.
  window.__OO_EMIT = async function (name, payload) {
    for (const cb of eventListeners.get(name) || []) await cb({ event: name, payload });
  };

  window.__OO_RUN_SUITE = async function (suiteName, tests, opts = {}) {
    const params = new URLSearchParams(window.location.search);
    const filter = (params.get("__oo_filter") || "").trim().toLowerCase();
    const activeTests = filter ? tests.filter(([name]) => name.toLowerCase().includes(filter)) : tests;
    const postProgress = async (res) => {
      try {
        await fetch("/__harness/progress", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(res),
        });
      } catch (_) {}
    };
    const postReport = async (results) => {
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

    if (activeTests.length === 0) {
      const emptyRes = [{ name: `Filter "${filter}" matched 0 tests`, ok: false, detail: `Available: ${tests.map(([n]) => n).join(" | ")}` }];
      await postProgress(emptyRes[0]);
      await postReport(emptyRes);
      return;
    }

    if (opts && opts.isolate) {
      const storeKey = "__OO_ISO_" + suiteName;
      const idx = Math.max(0, parseInt(params.get("__oo_test") || "0", 10) || 0);
      if (idx === 0) {
        try { sessionStorage.removeItem(storeKey); } catch (_) {}
      }
      let results = [];
      try {
        results = JSON.parse(sessionStorage.getItem(storeKey) || "[]");
      } catch (_) {
        results = [];
      }
      const [name, fn] = activeTests[idx];
      let res;
      if (testErrors.length > 0) {
        res = { name, ok: false, detail: `Boot errors: ${testErrors.join(" | ")}` };
      } else {
        const errStart = testErrors.length;
        try {
          await fn();
          const newErrs = testErrors.slice(errStart);
          res = newErrs.length > 0
            ? { name, ok: false, detail: `Console/Runtime errors: ${newErrs.join(" | ")}` }
            : { name, ok: true, detail: "" };
        } catch (err) {
          res = { name, ok: false, detail: String(err && err.stack ? err.stack : err) };
        }
      }
      results.push(res);
      await postProgress(res);
      if (idx + 1 < activeTests.length) {
        try { sessionStorage.setItem(storeKey, JSON.stringify(results)); } catch (_) {}
        const nextUrl = new URL(window.location.href);
        nextUrl.searchParams.set("__oo_test", String(idx + 1));
        window.location.replace(nextUrl.toString());
        return;
      }
      const errEnd = testErrors.length;
      await new Promise((r) => setTimeout(r, 250));
      if (testErrors.length > errEnd) {
        results.push({ name: "Teardown (no late errors)", ok: false, detail: testErrors.slice(errEnd).join(" | ") });
      }
      try { sessionStorage.removeItem(storeKey); } catch (_) {}
      await postReport(results);
      return;
    }

    const results = [];
    // Errors raised while the window booted (before the first test) must not go unreported.
    if (testErrors.length > 0) {
      results.push({ name: "Boot (no errors before first test)", ok: false, detail: testErrors.join(" | ") });
    }
    for (const [name, fn] of activeTests) {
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
      // Stream each result so a suite-level timeout still shows how far it got.
      await postProgress(results[results.length - 1]);
    }
    // Catch async errors triggered by the last test's actions (e.g. a delayed refresh).
    const errEnd = testErrors.length;
    await new Promise((r) => setTimeout(r, 300));
    if (testErrors.length > errEnd) {
      results.push({ name: "Teardown (no late errors)", ok: false, detail: testErrors.slice(errEnd).join(" | ") });
    }
    await postReport(results);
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

  // Shared helpers so suites assert on fresh IPC calls and visible UI state, never on fixed sleeps.
  const $ = (id) => document.getElementById(id);
  window.__OO_T = {
    $,
    count: (cmd) => ipcLog.filter((x) => x.cmd === cmd).length,
    calls: (cmd) => ipcLog.filter((x) => x.cmd === cmd),
    // Runs `action`, then waits for a NEW invocation of `cmd` (optionally matching `pred`) and returns it.
    async expectIpc(cmd, action, pred = () => true, timeoutMs = 4000) {
      const before = ipcLog.length;
      await action();
      return window.__OO_WAIT_FOR(
        () => ipcLog.slice(before).reverse().find((x) => x.cmd === cmd && pred(x.args || {})),
        timeoutMs,
        () => `new ${cmd} IPC (saw: ${ipcLog.slice(before).map((x) => x.cmd).join(",") || "none"})`
      );
    },
    // Asserts that `action` does NOT invoke `cmd` within `ms`.
    async expectNoIpc(cmd, action, ms = 300) {
      const before = ipcLog.length;
      await action();
      await new Promise((r) => setTimeout(r, ms));
      const hit = ipcLog.slice(before).find((x) => x.cmd === cmd);
      if (hit) throw new Error(`Assertion failed: unexpected ${cmd} IPC ${JSON.stringify(hit.args)}`);
    },
    // checkVisibility() handles position:fixed modals (offsetParent is null for those) and hidden ancestors.
    visible: (id) => { const el = $(id); return !!el && !el.classList.contains("hidden") && el.checkVisibility(); },
    hidden: (id) => { const el = $(id); return !el || el.classList.contains("hidden") || !el.checkVisibility(); },
    text: (id) => ($(id)?.textContent || ""),
    rows: (sel = "#message-list .msg-row") => Array.from(document.querySelectorAll(sel)),
    rowSubjects: () => Array.from(document.querySelectorAll("#message-list .msg-row")).map((r) => r.textContent || ""),
    // Sets a form field the way typing does: value + input + change events.
    setInput(elOrId, value) {
      const el = typeof elOrId === "string" ? $(elOrId) : elOrId;
      if (!el) throw new Error(`Assertion failed: input ${elOrId} missing`);
      el.focus();
      if (el.type === "checkbox") el.checked = Boolean(value);
      else el.value = value;
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    },
    key(key, opts = {}, target = document) {
      const init = { key, bubbles: true, cancelable: true, ...opts };
      target.dispatchEvent(new KeyboardEvent("keydown", init));
      target.dispatchEvent(new KeyboardEvent("keyup", init));
    },
    ribbon(name) {
      document.querySelector(`.ribbon-tab[data-ribbon="${name}"]`).click();
      return window.__OO_WAIT_FOR(() => window.__OO_T.visible(`rib-${name}`), 3000, `ribbon panel rib-${name}`);
    },
    folderRow(storeId, name) {
      return Array.from(document.querySelectorAll("#folder-tree .folder-row")).find(
        (el) => (storeId instanceof RegExp ? storeId.test(el.dataset.storeId || "") : el.dataset.storeId === storeId) && el.textContent.includes(name)
      );
    },
  };
})();
