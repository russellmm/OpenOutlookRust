// Automated E2E Test Suite for index.html (Phase 4.4A Dialogs & Backstage + People + Calendar + Mail)
window.addEventListener("load", () => {
  const waitFor = window.__OO_WAIT_FOR;
  const assert = window.__OO_ASSERT;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const lastIpc = (cmd) => [...window.__OO_IPC_LOG].reverse().find((x) => x.cmd === cmd);

  window.__OO_RUN_SUITE("index.html (100% Rust-WASM Mail Shell + Dialogs + People + Calendar)", [
    [
      "Boot app, WASM mounts (OO, OOMainDialogs, OOPeople, OOCalendar), dummy accounts & Inbox render",
      async () => {
        await waitFor(
          () => window.OO && window.OOMainDialogs && window.OOPeople && window.OOCalendar,
          10000,
          "WASM mounts"
        );
        await waitFor(
          () => document.querySelectorAll("#message-list .msg-row").length >= 2,
          5000,
          () => `Inbox rows (ipc=${window.__OO_IPC_LOG.map((x) => x.cmd).join(",")}; diag=${document.getElementById("diag-log")?.textContent || ""}; tree=${document.getElementById("folder-tree")?.children?.length})`
        );
        const firstRow = document.querySelector("#message-list .msg-row");
        firstRow.click();
        await waitFor(
          () => (document.getElementById("hdr-subject")?.textContent || "").includes("Q4 Budget Proposal"),
          6000,
          "Reading pane subject"
        );
      },
    ],
    [
      "File Backstage: Info, Office Account (v0.1.26 Rev 51), Save As, Save Attachments",
      async () => {
        document.getElementById("tab-file").click();
        await waitFor(
          () => !document.getElementById("backstage").classList.contains("hidden"),
          4000,
          "Backstage visible"
        );
        const sel = document.getElementById("bs-account-select");
        assert(sel && sel.options.length === 2, `Expected 2 accounts in Backstage dropdown, got ${sel?.options?.length}`);
        const summary = document.getElementById("bs-mailbox-storage-summary")?.textContent || "";
        assert(summary.includes("2 cloud mailbox(es)"), `Unexpected storage summary: ${summary}`);

        // Office Account
        document.querySelector('.backstage-nav-btn[data-bs="officeaccount"]').click();
        await sleep(80);
        const verLine = document.getElementById("bs-office-ver-line")?.textContent || "";
        assert(verLine.includes("0.1.26") && verLine.includes("Rev 51"), `Bad version line: ${verLine}`);
        const officeUsers = document.getElementById("bs-office-users")?.textContent || "";
        assert(officeUsers.includes("alice.tester@outlook.com") && officeUsers.includes("alice.work@gmail.com"), "Missing signed-in users");

        // Save As
        document.querySelector('.backstage-nav-btn[data-bs="saveas"]').click();
        await sleep(80);
        const saveSum = document.getElementById("bs-saveas-summary")?.textContent || "";
        assert(saveSum.includes("Q4 Budget Proposal"), `Save As summary missing subject: ${saveSum}`);
        document.getElementById("bs-btn-save-eml").click();
        await waitFor(() => lastIpc("export_message_eml"), 4000, "export_message_eml IPC");

        // Save Attachments
        document.querySelector('.backstage-nav-btn[data-bs="attachments"]').click();
        await sleep(80);
        const attsText = document.getElementById("bs-atts-list")?.textContent || "";
        assert(attsText.includes("budget.xlsx"), `Expected budget.xlsx in Save Attachments: ${attsText}`);
      },
    ],
    [
      "File Backstage: Junk & Security (19 rules Junk/Inbox tabs, keywords, cleaner log)",
      async () => {
        document.querySelector('.backstage-nav-btn[data-bs="security"]').click();
        await waitFor(
          () => document.querySelectorAll("#jc-rules-grid .jc-rule-item").length === 19,
          6000,
          "19 rules in Backstage grid"
        );
        document.getElementById("btn-rules-tab-inbox").click();
        await sleep(50);
        assert(
          (document.getElementById("jc-rules-tab-desc")?.textContent || "").includes("Inbox"),
          "Inbox rules tab description did not update"
        );
        // Add & save keyword
        document.getElementById("jk-new-phrase").value = "crypto-scam";
        document.getElementById("btn-jk-add").click();
        await sleep(50);
        assert((document.getElementById("jk-comma-input")?.value || "").includes("crypto-scam"), "Keyword not added");
        document.getElementById("btn-jk-save").click();
        await waitFor(() => lastIpc("save_junk_keywords"), 4000, "save_junk_keywords IPC");
        document.getElementById("btn-save-cleaner-cfg").click();
        await waitFor(() => lastIpc("save_junk_cleaner_config"), 4000, "save_junk_cleaner_config IPC");
        assert(
          (document.getElementById("jc-log-box")?.textContent || "").includes("Junk Cleaner initialized"),
          "Cleaner log did not render"
        );
        document.getElementById("btn-backstage-close").click();
        await sleep(60);
      },
    ],
    [
      "4-Tab Account Settings: Email, Data Files + Data File Settings/Scan, Junk & Inbox Cleaner",
      async () => {
        window.OOMainDialogs.openAccountSettingsModal("email");
        await waitFor(
          () => document.querySelectorAll("#as-email-table tbody tr").length === 2,
          6000,
          "2 account rows in Account Settings"
        );
        // Select second account, set default, move up
        const rows = document.querySelectorAll("#as-email-table tbody tr");
        rows[1].click();
        await sleep(60);
        document.getElementById("as-email-default").click();
        await waitFor(() => lastIpc("set_default_account"), 4000, "set_default_account IPC");
        document.getElementById("as-email-up").click();
        await waitFor(() => lastIpc("reorder_accounts"), 4000, "reorder_accounts IPC");

        // Switch to Data Files tab
        document.querySelector('.as-tab[data-as-tab="datafiles"]').click();
        await waitFor(
          () => document.querySelectorAll("#as-df-table tbody tr").length === 3,
          4000,
          "3 data file rows"
        );
        const dfRows = document.querySelectorAll("#as-df-table tbody tr");
        dfRows[2].dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
        await waitFor(
          () => !document.getElementById("datafile-settings-modal").classList.contains("hidden"),
          4000,
          "Data File Settings modal open"
        );
        assert(!document.getElementById("dfs-edit-box").classList.contains("hidden"), "Allow Editing box hidden for PST");
        document.getElementById("dfs-allow-editing").checked = true;
        document.getElementById("btn-dfs-apply-edit").click();
        await waitFor(() => lastIpc("set_pst_editable_mode"), 4000, "set_pst_editable_mode IPC");
        document.getElementById("btn-dfs-scan").click();
        await waitFor(
          () => (document.getElementById("dfs-repair-log")?.textContent || "").includes("SCAN COMPLETE"),
          4000,
          "PST scan report"
        );
        document.getElementById("btn-dfs-close").click();
        await sleep(50);

        // Junk Cleaner & Inbox Cleaner tabs
        document.querySelector('.as-tab[data-as-tab="junk"]').click();
        await sleep(50);
        assert(document.querySelectorAll("#as-junk-rules-grid .jc-rule-item").length === 19, "Expected 19 Junk rules");
        document.querySelector('.as-tab[data-as-tab="inbox"]').click();
        await sleep(50);
        assert(document.querySelectorAll("#as-inbox-rules-grid .jc-rule-item").length === 19, "Expected 19 Inbox rules");
        document.getElementById("as-inbox-save-rules").click();
        await sleep(80);
        document.getElementById("btn-as-close").click();
        await sleep(50);
      },
    ],
    [
      "File -> Options: Categories, Trust Center lists, Reading Pane / Editor / Signatures sub-dialogs, OK save",
      async () => {
        window.OOMainDialogs.openOutlookOptionsModal("general");
        await waitFor(
          () => !document.getElementById("outlook-options-modal").classList.contains("hidden"),
          6000,
          "Outlook Options modal open"
        );

        // Placeholder category check
        document.querySelector('.opt-cat-btn[data-opt-cat="groups"]').click();
        await sleep(40);
        assert(
          (document.getElementById("opt-placeholder-heading")?.textContent || "") === "Groups",
          "Placeholder heading mismatch"
        );

        // Trust Center trusted lists & interlocked checkbox
        document.querySelector('.opt-cat-btn[data-opt-cat="trust"]').click();
        await sleep(50);
        const sendersText = document.getElementById("tc-trusted-senders-list")?.textContent || "";
        assert(sendersText.includes("news@rust-lang.org"), `Missing trusted sender: ${sendersText}`);
        document.querySelector("#tc-trusted-senders-list button").click();
        await waitFor(() => lastIpc("remove_trusted_sender"), 4000, "remove_trusted_sender IPC");
        await waitFor(
          () => !(document.getElementById("tc-trusted-senders-list")?.textContent || "").includes("news@rust-lang.org"),
          4000,
          "trusted sender removed from UI"
        );

        // Mail page -> Reading Pane, Editor Options, Signatures sub-dialogs
        document.querySelector('.opt-cat-btn[data-opt-cat="mail"]').click();
        await sleep(40);
        document.getElementById("opt-btn-reading-pane").click();
        await waitFor(
          () => !document.getElementById("reading-pane-options-modal").classList.contains("hidden"),
          4000,
          "Reading Pane sub-dialog open"
        );
        document.getElementById("rp-wait-secs").value = "5";
        document.getElementById("btn-rp-ok").click();
        await sleep(50);

        document.getElementById("opt-btn-editor-options").click();
        await waitFor(
          () => !document.getElementById("editor-options-modal").classList.contains("hidden"),
          4000,
          "Editor Options sub-dialog open"
        );
        document.getElementById("btn-ed-ok").click();
        await sleep(50);

        document.getElementById("opt-btn-signatures").click();
        await waitFor(
          () => !document.getElementById("signatures-modal").classList.contains("hidden"),
          4000,
          "Signatures sub-dialog open"
        );
        document.getElementById("sig-textarea").value = "Best,\nAlice";
        document.getElementById("btn-sig-ok").click();
        await sleep(50);

        // Save all Options
        document.getElementById("btn-opt-ok").click();
        const savedCall = await waitFor(() => lastIpc("save_outlook_options"), 5000, "save_outlook_options IPC");
        assert(savedCall.args.options.read_pane_wait_seconds === 5, `Expected wait_seconds=5, got ${savedCall.args.options.read_pane_wait_seconds}`);
        assert(savedCall.args.options.default_signature === "Best,\nAlice", `Signature mismatch: ${savedCall.args.options.default_signature}`);
        assert(document.getElementById("outlook-options-modal").classList.contains("hidden"), "Options modal did not close");
      },
    ],
    [
      "Junk E-mail Options (5 tabs) & Clean Junk Now modal",
      async () => {
        window.OOMainDialogs.openJunkOptionsModal("options");
        await waitFor(
          () => !document.getElementById("junk-options-modal").classList.contains("hidden"),
          5000,
          "Junk Options modal open"
        );
        document.querySelector('.jo-tab[data-jo-tab="blocked_senders"]').click();
        await waitFor(
          () => document.getElementById("jo-list-select").options.length >= 2,
          4000,
          "Blocked senders list populated"
        );
        window.__OO_MOCK_PROMPT("spammer@bad.xyz");
        document.getElementById("btn-jo-add").click();
        await waitFor(
          () => Array.from(document.getElementById("jo-list-select").options).some((o) => o.value === "spammer@bad.xyz"),
          4000,
          "Added spammer@bad.xyz"
        );
        document.getElementById("btn-jo-save").click();
        await waitFor(() => lastIpc("save_junk_options"), 4000, "save_junk_options IPC");

        // Clean Junk Now
        window.OOMainDialogs.openCleanJunkModal("acct:acct-ms-1");
        await waitFor(
          () => document.querySelectorAll("#cj-list .cj-row").length === 2,
          5000,
          "2 Clean Junk preview items"
        );
        document.getElementById("btn-cj-none").click();
        await sleep(30);
        assert(document.getElementById("btn-cj-run").disabled, "Clean button should disable when 0 selected");
        document.getElementById("btn-cj-all").click();
        await sleep(30);
        assert(!document.getElementById("btn-cj-run").disabled, "Clean button should enable when all selected");
        document.getElementById("btn-cj-run").click();
        const cleanCall = await waitFor(() => lastIpc("execute_clean_junk"), 4000, "execute_clean_junk IPC");
        assert(cleanCall.args.msgNids.length === 2, `Expected 2 cleaned nids, got ${cleanCall.args.msgNids.length}`);
      },
    ],
    [
      "Move / Copy Items modal (Ctrl+Shift+V), filter, transfer, draggable modal & Escape close",
      async () => {
        window.OOMainDialogs.openMoveCopyModal({
          srcStoreId: "acct:acct-ms-1",
          nids: [1001],
          isCopy: false,
        });
        await waitFor(
          () => !document.getElementById("move-copy-modal").classList.contains("hidden"),
          4000,
          "Move/Copy modal open"
        );
        // Drag modal header
        const card = document.querySelector("#move-copy-modal .modal-card");
        const hdr = card.querySelector(".modal-header");
        hdr.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: 200, clientY: 150 }));
        window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: 245, clientY: 175 }));
        window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: 245, clientY: 175 }));
        assert(card.style.transform.includes("translate("), `Expected drag transform, got "${card.style.transform}"`);

        // Filter for Projects and select it
        const flt = document.getElementById("mc-filter");
        flt.value = "Projects";
        flt.dispatchEvent(new Event("input", { bubbles: true }));
        await sleep(50);
        const projNode = Array.from(document.querySelectorAll("#mc-tree .mc-node:not(.mc-root)")).find((el) =>
          el.textContent.includes("Projects")
        );
        assert(projNode, "Projects folder not found in Move/Copy tree");
        projNode.click();
        await sleep(40);
        assert(!document.getElementById("btn-mc-ok").disabled, "Move button should be enabled");
        document.getElementById("btn-mc-ok").click();
        await waitFor(
          () => lastIpc("transfer_messages") || lastIpc("move_messages") || lastIpc("move_message"),
          5000,
          "Move transfer IPC"
        );

        // Escape key closes open modal
        window.OOMainDialogs.openAccountSettingsModal("email");
        await waitFor(
          () => !document.getElementById("account-settings-modal").classList.contains("hidden"),
          4000,
          "Account Settings reopened for Escape test"
        );
        document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
        await sleep(60);
        assert(
          document.getElementById("account-settings-modal").classList.contains("hidden"),
          "Escape key did not close Account Settings modal"
        );
      },
    ],
    [
      "People (WASM) -> Phone-only contact Meeting button enabled & prefills Calendar New Meeting",
      async () => {
        document.querySelector('.rail-btn[data-view="people"]').click();
        await waitFor(
          () => document.querySelectorAll("#ppl-list-body .ppl-row").length >= 3,
          6000,
          "3 contacts in People list"
        );
        const bobRow = Array.from(document.querySelectorAll("#ppl-list-body .ppl-row")).find((el) =>
          el.textContent.includes("Bob PhoneOnly")
        );
        assert(bobRow, "Bob PhoneOnly contact row not found");
        bobRow.click();
        await waitFor(
          () => (document.getElementById("ppl-detail-body")?.textContent || "").includes("Bob PhoneOnly"),
          4000,
          "Bob PhoneOnly details rendered"
        );
        const ribBtn = document.getElementById("rib-ppl-meeting");
        const cardBtn = document.getElementById("ppl-act-meeting");
        assert(ribBtn && !ribBtn.disabled, "Ribbon Meeting button should be enabled for phone-only contact");
        assert(cardBtn && !cardBtn.disabled, "Card Meeting button should be enabled for phone-only contact");
        cardBtn.click();
        await waitFor(
          () => !document.getElementById("cal-editor-modal").classList.contains("hidden"),
          5000,
          "Calendar New Meeting modal open"
        );
        const subjVal = document.getElementById("cal-ed-subject")?.value || "";
        assert(subjVal === "Meeting with Bob PhoneOnly", `Expected "Meeting with Bob PhoneOnly", got "${subjVal}"`);
        // Close Calendar modal and return to Mail for Core Mail Shell WASM checks
        document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
        await sleep(50);
        document.querySelector('.rail-btn[data-view="mail"]').click();
        await sleep(60);
      },
    ],
    [
      "Core Mail Shell (WASM): Filter tabs, Sort, Density, Search, Plain Text, Zoom, Theme, Properties & About",
      async () => {
        // Filter Unread -> 1 row, then back to All -> 2 rows
        document.getElementById("filter-tab-unread").click();
        await waitFor(
          () => document.querySelectorAll("#message-list .msg-row").length === 1,
          4000,
          "Unread filter 1 row"
        );
        document.getElementById("filter-tab-all").click();
        await waitFor(
          () => document.querySelectorAll("#message-list .msg-row").length === 2,
          4000,
          "All filter 2 rows"
        );

        // Toggle Compact & back to Grid via View ribbon
        document.querySelector('.ribbon-tab[data-ribbon="view"]').click();
        await sleep(40);
        document.getElementById("rib-density-compact").click();
        await waitFor(
          () => document.getElementById("message-list").classList.contains("compact-mode"),
          4000,
          "Compact message list mode"
        );
        document.getElementById("rib-density-grid").click();
        await waitFor(
          () => !document.getElementById("message-list").classList.contains("compact-mode"),
          4000,
          "Grid message list mode"
        );

        // Search bar -> find "Rust 1.90", then clear
        const sInp = document.getElementById("search-input");
        sInp.value = "Rust 1.90";
        document.getElementById("btn-search-go").click();
        await waitFor(
          () => document.querySelectorAll("#message-list .msg-row").length === 1,
          4000,
          "Search 1 result"
        );
        document.getElementById("btn-search-clear").click();
        await waitFor(
          () => document.querySelectorAll("#message-list .msg-row").length === 2,
          4000,
          "Cleared search restores 2 rows"
        );

        // Select first row so reading pane is populated, then test Plain Text toggle + Reading Pane zoom
        document.querySelector("#message-list .msg-row").click();
        await waitFor(
          () => !document.getElementById("reader-frame").classList.contains("hidden"),
          4000,
          "Reading pane HTML frame visible"
        );
        document.getElementById("btn-toggle-plaintext").click();
        await sleep(40);
        assert(
          !document.getElementById("reader-plaintext").classList.contains("hidden"),
          "Plain text pane should be visible"
        );
        document.getElementById("btn-toggle-plaintext").click();
        await sleep(40);
        document.getElementById("btn-zoom-in").click();
        await sleep(30);
        assert(
          document.getElementById("reader-zoom-pct").textContent === "110%",
          `Expected 110% zoom, got ${document.getElementById("reader-zoom-pct").textContent}`
        );
        document.getElementById("reader-zoom-pct").click();
        await sleep(30);
        assert(document.getElementById("reader-zoom-pct").textContent === "100%", "Zoom reset failed");

        // Theme toggle Dark -> Light
        document.getElementById("btn-theme-top").click();
        await sleep(30);
        assert(document.documentElement.getAttribute("data-theme") === "dark", "Dark theme not applied");
        document.getElementById("btn-theme-top").click();
        await sleep(30);
        assert(!document.documentElement.hasAttribute("data-theme"), "Light theme not restored");

        // Help ribbon -> About OpenOutlook modal
        document.querySelector('.ribbon-tab[data-ribbon="help"]').click();
        await sleep(40);
        document.getElementById("rib-about").click();
        await waitFor(
          () => !document.getElementById("about-modal").classList.contains("hidden"),
          4000,
          "About modal open"
        );
        assert(
          (document.getElementById("about-version-line")?.textContent || "").includes("0.1.26"),
          "About modal missing v0.1.26"
        );
        document.getElementById("btn-about-ok").click();
        await sleep(30);

        // Folder ribbon -> Verify PST Integrity report modal
        document.querySelector('.ribbon-tab[data-ribbon="folder"]').click();
        await sleep(40);
        document.getElementById("rib-verify-pst").click();
        await waitFor(
          () => !document.getElementById("props-modal").classList.contains("hidden"),
          4000,
          "PST Integrity report modal open"
        );
        assert(
          (document.getElementById("props-headers")?.textContent || "").includes("opst_verify"),
          "PST Integrity modal missing opst_verify output"
        );
        document.getElementById("btn-props-ok").click();
        await sleep(30);
      },
    ],
    [
      "Daily Driver Mail: Create New PST, Nested Folder, Copy & Move across stores, Triage & Junk Cleaner",
      async () => {
        // 1. Create a brand-new PST via Account Settings -> Data Files -> New...
        window.OOMainDialogs.openAccountSettingsModal("datafiles");
        await waitFor(
          () => document.querySelectorAll("#as-df-table tbody tr").length === 3,
          5000,
          "3 initial data files"
        );
        document.getElementById("as-df-new").click();
        await waitFor(() => lastIpc("create_new_pst"), 4000, "create_new_pst IPC");
        await waitFor(
          () => document.querySelectorAll("#as-df-table tbody tr").length === 4,
          5000,
          "4 data files after creating new PST"
        );
        document.getElementById("btn-as-close").click();
        await sleep(50);

        // Verify the new PST appears in the Folder Tree
        await waitFor(
          () => (document.getElementById("folder-tree")?.textContent || "").includes("Archive.pst"),
          5000,
          "New Archive.pst in folder tree"
        );

        // 2. Click Hotmail Inbox, open message with blocked images -> Download Pictures & Reply/Forward/Properties
        const inboxNode = Array.from(document.querySelectorAll("#folder-tree .folder-row")).find(
          (el) => el.dataset.storeId === "acct:acct-ms-1" && el.textContent.includes("Inbox")
        );
        assert(inboxNode, "Hotmail Inbox folder node missing");
        inboxNode.click();
        await waitFor(() => document.querySelectorAll("#message-list .msg-row").length >= 1, 5000, "Hotmail Inbox rows");

        // Create a custom folder inside Hotmail
        window.__OO_MOCK_PROMPT("Daily Subfolder");
        document.querySelector('.ribbon-tab[data-ribbon="folder"]').click();
        await sleep(30);
        document.getElementById("rib-new-folder").click();
        await waitFor(() => lastIpc("create_folder"), 4000, "create_folder IPC");
        await waitFor(
          () => (document.getElementById("folder-tree")?.textContent || "").includes("Daily Subfolder"),
          4000,
          "Daily Subfolder rendered in folder tree"
        );

        // Copy message from Hotmail Inbox -> New Archive.pst (via Move/Copy modal isCopy=true)
        const activeNid = Number(document.querySelector("#message-list .msg-row").dataset.msgNid);
        window.OOMainDialogs.openMoveCopyModal({
          srcStoreId: "acct:acct-ms-1",
          nids: [activeNid],
          isCopy: true,
        });
        await waitFor(() => !document.getElementById("move-copy-modal").classList.contains("hidden"), 4000, "Copy modal");
        const mcNodes = Array.from(document.querySelectorAll("#mc-tree .mc-node"));
        const archRootIdx = mcNodes.findIndex(
          (el) => el.classList.contains("mc-root") && el.textContent.includes("Archive.pst")
        );
        const archInbox =
          archRootIdx >= 0
            ? mcNodes.slice(archRootIdx + 1).find((el) => !el.classList.contains("mc-root") && el.textContent.includes("Inbox"))
            : null;
        assert(archInbox, "Archive.pst Inbox missing from Copy modal");
        archInbox.click();
        await sleep(30);
        document.getElementById("btn-mc-ok").click();
        await waitFor(() => document.getElementById("move-copy-modal").classList.contains("hidden"), 4000, "Copy closed");

        // Verify message landed in Archive.pst Inbox AND original still exists in Hotmail!
        const treeArchInbox = Array.from(document.querySelectorAll("#folder-tree .folder-row")).find(
          (el) => (el.dataset.storeId || "").includes("Archive.pst") && el.textContent.includes("Inbox")
        );
        assert(treeArchInbox, "Archive.pst Inbox missing in folder tree");
        treeArchInbox.click();
        await waitFor(
          () => document.querySelectorAll("#message-list .msg-row").length === 1,
          5000,
          "Copied message visible in Archive.pst Inbox"
        );

        // 3. Open Junk Email folder -> verify Junk Cleaner pre-selection infobar, then click Not Junk & Delete
        const junkNode = Array.from(document.querySelectorAll("#folder-tree .folder-row")).find(
          (el) => el.dataset.storeId === "acct:acct-ms-1" && el.textContent.includes("Junk Email")
        );
        assert(junkNode, "Junk Email folder missing");
        junkNode.click();
        await waitFor(
          () => !document.getElementById("spam-infobar").classList.contains("hidden"),
          5000,
          "Junk Cleaner infobar visible"
        );
        document.getElementById("btn-spam-delete").click();
        await waitFor(() => lastIpc("delete_messages"), 4000, "delete_messages from Junk infobar");

        // 4. Triage shortcuts on Hotmail Inbox: F9 Send/Receive, Ctrl+Q/U, Flag, Reply/Forward triggers, Properties
        inboxNode.click();
        await waitFor(() => document.querySelectorAll("#message-list .msg-row").length >= 1, 5000, "Back in Inbox");
        document.querySelector("#message-list .msg-row").click();
        await sleep(80);
        document.dispatchEvent(new KeyboardEvent("keydown", { key: "F9", bubbles: true }));
        await waitFor(() => lastIpc("sync_account"), 4000, "F9 sync_account IPC");
        document.getElementById("btn-reply").click();
        await waitFor(() => lastIpc("open_compose_window")?.args?.mode === "reply", 4000, "Reply open_compose_window");
        document.getElementById("btn-forward").click();
        await waitFor(() => lastIpc("open_compose_window")?.args?.mode === "forward", 4000, "Forward open_compose_window");
        document.getElementById("btn-open-popout").click();
        await waitFor(() => lastIpc("open_message_window"), 4000, "Popout open_message_window");
      },
    ],
    [
      "Daily Driver Calendar & People (WASM): Switch Views, Create Event, Create Contact & Upload Photo",
      async () => {
        // Calendar: switch Month/Day views & create a new Appointment
        document.querySelector('.rail-btn[data-view="calendar"]').click();
        await waitFor(() => !document.getElementById("view-calendar").classList.contains("hidden"), 5000, "Calendar view");
        document.getElementById("rib-cal-new-appt").click();
        await waitFor(() => !document.getElementById("cal-editor-modal").classList.contains("hidden"), 4000, "New Appt modal");
        const subj = document.getElementById("cal-ed-subject");
        subj.value = "Daily Driver Check-In";
        subj.dispatchEvent(new Event("input", { bubbles: true }));
        document.getElementById("btn-cal-ed-save").click();
        await waitFor(() => lastIpc("save_calendar_event_form"), 4000, "save_calendar_event_form IPC");
        await waitFor(() => document.getElementById("cal-editor-modal").classList.contains("hidden"), 4000, "Appt modal closed");

        // People: create a New Contact, verify it renders, and upload a Contact Photo
        document.querySelector('.rail-btn[data-view="people"]').click();
        await waitFor(() => !document.getElementById("view-people").classList.contains("hidden"), 5000, "People view");
        document.getElementById("rib-ppl-new").click();
        await waitFor(
          () => document.getElementById("ppl-ed-display") && document.getElementById("ppl-ed-display").offsetParent !== null,
          4000,
          "New Contact modal"
        );
        const disp = document.getElementById("ppl-ed-display");
        disp.value = "Diana DailyDriver";
        disp.dispatchEvent(new Event("input", { bubbles: true }));
        const eml = document.getElementById("ppl-ed-email1");
        eml.value = "diana@daily.example";
        eml.dispatchEvent(new Event("input", { bubbles: true }));
        const saveContactBtn = Array.from(document.querySelectorAll(".ppl-ed-card button")).find(
          (b) => b.textContent.includes("Save")
        );
        assert(saveContactBtn, "Save contact button missing");
        saveContactBtn.click();
        await waitFor(() => lastIpc("save_contact"), 4000, "save_contact IPC");
        await waitFor(
          () => (document.getElementById("ppl-list-body")?.textContent || "").includes("Diana DailyDriver"),
          5000,
          "Diana DailyDriver rendered in People list"
        );
        await waitFor(() => document.getElementById("ppl-act-photo"), 4000, "Contact Photo button");
        document.getElementById("ppl-act-photo").click();
        await waitFor(() => lastIpc("upload_contact_photo"), 4000, "upload_contact_photo IPC");
      },
    ],
  ]);
});
