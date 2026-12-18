// Automated E2E Test Suite for index.html (Mail Shell + Dialogs + Backstage + People + Calendar)
//
// Rules for this suite (see TEST_GAP_ANALYSIS.md §2):
//  * Open dialogs through the control a user would use (ribbon, Backstage, keyboard), not OOMainDialogs.open*().
//  * Every IPC check uses T.expectIpc, which only matches a call made AFTER the action (no stale matches).
//  * After each action, assert the visible outcome (row gone, modal closed, text changed), not just the IPC.
//  * No fixed sleeps: wait for the condition the next step depends on.
window.addEventListener("load", () => {
  const waitFor = window.__OO_WAIT_FOR;
  const assert = window.__OO_ASSERT;
  const T = window.__OO_T;
  const $ = T.$;
  const MS = "acct:acct-ms-1";

  const openBackstage = async (section) => {
    if (T.hidden("backstage")) {
      $("tab-file").click();
      await waitFor(() => T.visible("backstage"), 4000, "Backstage visible");
    }
    if (section) {
      document.querySelector(`.backstage-nav-btn[data-bs="${section}"]`).click();
      await waitFor(() => T.visible(`bs-${section}`), 3000, `Backstage section bs-${section}`);
    }
  };
  const closeBackstage = async () => {
    $("btn-backstage-close").click();
    await waitFor(() => T.hidden("backstage"), 3000, "Backstage closed");
  };
  const openAccountSettingsFromRibbon = async () => {
    await T.ribbon("send");
    $("rib-account-settings").click();
    await waitFor(() => T.visible("account-settings-modal"), 5000, "Account Settings modal via ribbon");
  };
  const selectRow = async (subject) => {
    const row = T.rows().find((r) => r.textContent.includes(subject));
    assert(row, `Row "${subject}" not in list: ${T.rowSubjects().join(" | ")}`);
    row.click();
    await waitFor(() => T.text("hdr-subject").includes(subject), 5000, `Reading pane shows "${subject}"`);
    return Number(row.dataset.msgNid);
  };
  const asTab = async (tab, readyCheck, label) => {
    document.querySelector(`.as-tab[data-as-tab="${tab}"]`).click();
    await waitFor(readyCheck, 4000, label);
  };
  const bootInbox = async () => {
    await waitFor(() => window.OO && window.OOMainDialogs && window.OOPeople && window.OOCalendar, 10000, "WASM mounts");
    await waitFor(
      () => T.rows().length === 3,
      5000,
      () => `3 Inbox rows (ipc=${window.__OO_IPC_LOG.map((x) => x.cmd).join(",")}; diag=${T.text("diag-log")})`
    );
  };

  const isolatedTests = [
    [
      "Boot: WASM mounts, both accounts in folder tree, Inbox renders, reading pane shows selection",
      async () => {
        const tree = T.text("folder-tree");
        assert(tree.includes("alice.tester@outlook.com") && tree.includes("alice.work@gmail.com"), `Folder tree missing an account: ${tree}`);
        await selectRow("Q4 Budget Proposal");
        assert(T.text("hdr-from").includes("Carol Designer") || document.body.textContent.includes("Carol Designer"), "Sender not shown in reading pane");
      },
    ],
    [
      "File Backstage: Info, Office Account, Save As (.eml for the selected message), Save Attachments",
      async () => {
        await selectRow("Q4 Budget Proposal");
        await openBackstage(); // Info is the default Backstage section (no nav button)
        const sel = $("bs-account-select");
        assert(sel && sel.options.length === 2, `Expected 2 accounts in Backstage dropdown, got ${sel?.options?.length}`);
        assert(T.text("bs-mailbox-storage-summary").includes("2 cloud mailbox(es)"), `Unexpected storage summary: ${T.text("bs-mailbox-storage-summary")}`);

        await openBackstage("officeaccount");
        await waitFor(() => T.text("bs-office-ver-line").includes("0.1.43") && T.text("bs-office-ver-line").includes("Rev 68"), 3000, "Version line");
        const officeUsers = T.text("bs-office-users");
        assert(officeUsers.includes("alice.tester@outlook.com") && officeUsers.includes("alice.work@gmail.com"), "Missing signed-in users");

        await openBackstage("saveas");
        await waitFor(() => T.text("bs-saveas-summary").includes("Q4 Budget Proposal"), 3000, "Save As summary shows selected message");
        const eml = await T.expectIpc("export_message_eml", () => $("bs-btn-save-eml").click());
        assert(JSON.stringify(eml.args).includes("1001"), `Save As exported the wrong message: ${JSON.stringify(eml.args)}`);

        await openBackstage("attachments");
        await waitFor(() => T.text("bs-atts-list").includes("budget.xlsx"), 3000, "budget.xlsx in Save Attachments");
      },
    ],
    [
      "File Backstage: Junk & Security (20 rules incl. Microsoft spam score, bulk cutoff picker, Junk/Inbox tabs, keyword add+save, cleaner config, log)",
      async () => {
        await openBackstage("security");
        await waitFor(() => document.querySelectorAll("#jc-rules-grid .jc-rule-item").length === 20, 6000, "20 rules in Backstage grid");
        const scl = document.querySelector('#jc-rules-grid input[data-rule-id="SpamScore"]');
        assert(scl && scl.checked, "Microsoft spam score rule missing or not on by default");
        assert($("jc-bulk-level").tagName === "SELECT" && $("jc-bulk-level").options.length === 9, "Bulk cutoff should be a 1-9 picker");
        assert($("jc-bulk-level").value === "5", `Bulk cutoff default ${$("jc-bulk-level").value}`);
        $("btn-rules-tab-inbox").click();
        await waitFor(() => T.text("jc-rules-tab-desc").includes("Inbox"), 3000, "Inbox rules tab description");
        $("btn-rules-tab-junk").click();
        await waitFor(() => !T.text("jc-rules-tab-desc").includes("Inbox") || T.text("jc-rules-tab-desc").includes("Junk"), 3000, "Junk rules tab description");

        T.setInput("jk-new-phrase", "crypto-scam");
        $("btn-jk-add").click();
        await waitFor(() => ($("jk-comma-input")?.value || "").includes("crypto-scam"), 3000, "Keyword added to list");
        const kw = await T.expectIpc("save_junk_keywords", () => $("btn-jk-save").click());
        assert(JSON.stringify(kw.args).includes("crypto-scam"), `Saved keywords missing new phrase: ${JSON.stringify(kw.args)}`);

        T.setInput("jc-bulk-level", "4");
        document.querySelector('#jc-rules-grid input[data-rule-id="SpamScore"]').click(); // grid was redrawn by the tab switches
        const cfgSave = await T.expectIpc("save_junk_cleaner_config", () => $("btn-save-cleaner-cfg").click());
        const jr = cfgSave.args.config?.junk_rules || {};
        assert(jr.bulk_level === 4, `Bulk cutoff not saved: ${JSON.stringify(jr)}`);
        assert(jr.delete_spam_score === false, `Spam score toggle not saved: ${JSON.stringify(jr)}`);
        assert(T.text("jc-log-box").includes("Junk Cleaner initialized"), "Cleaner log did not render");
        await closeBackstage();
      },
    ],
    [
      "Account Settings (opened from ribbon): Email default + reorder, Data File Settings edit/scan, Junk & Inbox rule tabs",
      async () => {
        await openAccountSettingsFromRibbon();
        await waitFor(() => document.querySelectorAll("#as-email-table tbody tr").length === 2, 6000, "2 account rows");
        document.querySelectorAll("#as-email-table tbody tr")[1].click();
        const def = await T.expectIpc("set_default_account", () => $("as-email-default").click());
        assert(def.args.accountId === "acct-gg-1", `Set Default targeted ${def.args.accountId}, expected acct-gg-1`);
        const reo = await T.expectIpc("reorder_accounts", () => $("as-email-up").click());
        assert(reo.args.accountIds?.[0] === "acct-gg-1", `Move Up produced order ${JSON.stringify(reo.args.accountIds)}`);
        await waitFor(() => (document.querySelector("#as-email-table tbody tr")?.textContent || "").includes("alice.work@gmail.com"), 3000, "Gmail row moved to top");

        await asTab("datafiles", () => document.querySelectorAll("#as-df-table tbody tr").length === 3, "3 data file rows");
        const dfRows = document.querySelectorAll("#as-df-table tbody tr");
        dfRows[2].dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
        await waitFor(() => T.visible("datafile-settings-modal"), 4000, "Data File Settings modal open");
        assert(T.visible("dfs-edit-box"), "Allow Editing box hidden for read-only PST");
        T.setInput("dfs-allow-editing", true);
        const ed = await T.expectIpc("set_pst_editable_mode", () => $("btn-dfs-apply-edit").click());
        assert(ed.args.allowEditing === true && String(ed.args.storeId).includes("Archive_2025.pst"), `Bad edit-mode args: ${JSON.stringify(ed.args)}`);
        // Applying re-opens the dialog with fresh data (list_data_files); clicking Scan before that lands is a race.
        await waitFor(() => window.__OO_IPC_LOG.slice(window.__OO_IPC_LOG.indexOf(ed)).some((x) => x.cmd === "list_data_files"), 4000, "Data File Settings refreshed after Apply");
        $("btn-dfs-scan").click();
        await waitFor(() => T.text("dfs-repair-log").includes("SCAN COMPLETE"), 4000, "PST scan report");
        $("btn-dfs-close").click();
        await waitFor(() => T.hidden("datafile-settings-modal"), 3000, "Data File Settings closed");

        await asTab("junk", () => document.querySelectorAll("#as-junk-rules-grid .jc-rule-item").length === 20, "20 Junk rules");
        await asTab("inbox", () => document.querySelectorAll("#as-inbox-rules-grid .jc-rule-item").length === 20, "20 Inbox rules");
        await T.expectIpc("save_junk_cleaner_config", () => $("as-inbox-save-rules").click());
        $("btn-as-close").click();
        await waitFor(() => T.hidden("account-settings-modal"), 3000, "Account Settings closed");
      },
    ],
    [
      "File -> Options (from Backstage): Groups placeholder, Trust Center remove, Reading Pane / Editor / Signatures, OK persists",
      async () => {
        await openBackstage();
        $("btn-backstage-options").click();
        await waitFor(() => T.visible("outlook-options-modal"), 6000, "Outlook Options modal open from Backstage");
        assert(!$("opt-close-to-tray").checked, "Close to tray should default to off");
        T.setInput("opt-close-to-tray", true);

        document.querySelector('.opt-cat-btn[data-opt-cat="groups"]').click();
        await waitFor(() => T.text("opt-placeholder-heading") === "Groups", 3000, "Groups placeholder heading");

        document.querySelector('.opt-cat-btn[data-opt-cat="trust"]').click();
        await waitFor(() => T.text("tc-trusted-senders-list").includes("news@rust-lang.org"), 3000, "Trusted sender listed");
        const rm = await T.expectIpc("remove_trusted_sender", () => document.querySelector("#tc-trusted-senders-list button").click());
        assert(rm.args.email === "news@rust-lang.org", `Removed wrong sender: ${rm.args.email}`);
        await waitFor(() => !T.text("tc-trusted-senders-list").includes("news@rust-lang.org"), 4000, "Trusted sender removed from UI");

        document.querySelector('.opt-cat-btn[data-opt-cat="mail"]').click();
        await waitFor(() => T.visible("opt-btn-reading-pane"), 3000, "Mail options page");
        $("opt-btn-reading-pane").click();
        await waitFor(() => T.visible("reading-pane-options-modal"), 4000, "Reading Pane sub-dialog open");
        T.setInput("rp-wait-secs", "5");
        $("btn-rp-ok").click();
        await waitFor(() => T.hidden("reading-pane-options-modal"), 3000, "Reading Pane sub-dialog closed");

        $("opt-btn-editor-options").click();
        await waitFor(() => T.visible("editor-options-modal"), 4000, "Editor Options sub-dialog open");
        $("btn-ed-ok").click();
        await waitFor(() => T.hidden("editor-options-modal"), 3000, "Editor Options closed");

        $("opt-btn-signatures").click();
        await waitFor(() => T.visible("signatures-modal"), 4000, "Signatures sub-dialog open");
        T.setInput("sig-textarea", "Best,\nAlice");
        $("btn-sig-ok").click();
        await waitFor(() => T.hidden("signatures-modal"), 3000, "Signatures closed");

        const saved = await T.expectIpc("save_outlook_options", () => $("btn-opt-ok").click(), () => true, 5000);
        assert(saved.args.options.close_to_tray === true, `Expected close_to_tray=true, got ${saved.args.options.close_to_tray}`);
        assert(saved.args.options.read_pane_wait_seconds === 5, `Expected wait_seconds=5, got ${saved.args.options.read_pane_wait_seconds}`);
        assert(saved.args.options.default_signature === "Best,\nAlice", `Signature mismatch: ${saved.args.options.default_signature}`);
        await waitFor(() => T.hidden("outlook-options-modal"), 3000, "Options modal closed");
        if (T.visible("backstage")) await closeBackstage();
      },
    ],
    [
      "Options Cancel discards edits; reopening shows the saved values",
      async () => {
        // Save a signature first so this test is self-contained under per-test isolation.
        await openBackstage();
        $("btn-backstage-options").click();
        await waitFor(() => T.visible("outlook-options-modal"), 6000, "Options opened");
        document.querySelector('.opt-cat-btn[data-opt-cat="mail"]').click();
        await waitFor(() => T.visible("opt-btn-signatures"), 3000, "Mail page");
        $("opt-btn-signatures").click();
        await waitFor(() => T.visible("signatures-modal"), 4000, "Signatures open");
        T.setInput("sig-textarea", "Best,\nAlice");
        $("btn-sig-ok").click();
        await waitFor(() => T.hidden("signatures-modal"), 3000, "Signatures closed");
        await T.expectIpc("save_outlook_options", () => $("btn-opt-ok").click(), () => true, 5000);
        await waitFor(() => T.hidden("outlook-options-modal"), 3000, "Options saved & closed");
        if (T.visible("backstage")) await closeBackstage();

        // Reopen, edit, and Cancel: edits must be discarded.
        await openBackstage();
        $("btn-backstage-options").click();
        await waitFor(() => T.visible("outlook-options-modal"), 6000, "Options reopened");
        document.querySelector('.opt-cat-btn[data-opt-cat="mail"]').click();
        await waitFor(() => T.visible("opt-btn-signatures"), 3000, "Mail page");
        $("opt-btn-signatures").click();
        await waitFor(() => T.visible("signatures-modal"), 4000, "Signatures open");
        assert($("sig-textarea").value === "Best,\nAlice", `Saved signature not shown on reopen: ${JSON.stringify($("sig-textarea").value)}`);
        T.setInput("sig-textarea", "SHOULD NOT SAVE");
        $("btn-sig-ok").click();
        await waitFor(() => T.hidden("signatures-modal"), 3000, "Signatures closed");
        await T.expectNoIpc("save_outlook_options", () => $("btn-opt-cancel").click());
        await waitFor(() => T.hidden("outlook-options-modal"), 3000, "Options closed by Cancel");

        // Reopen once more and verify the cancelled edit did not stick.
        $("btn-backstage-options").click();
        await waitFor(() => T.visible("outlook-options-modal"), 6000, "Options reopened after Cancel");
        document.querySelector('.opt-cat-btn[data-opt-cat="mail"]').click();
        await waitFor(() => T.visible("opt-btn-signatures"), 3000, "Mail page after Cancel");
        $("opt-btn-signatures").click();
        await waitFor(() => T.visible("signatures-modal"), 4000, "Signatures open after Cancel");
        assert($("sig-textarea").value === "Best,\nAlice", `Cancelled edit persisted: ${JSON.stringify($("sig-textarea").value)}`);
        $("btn-sig-cancel").click();
        await waitFor(() => T.hidden("signatures-modal"), 3000, "Signatures closed");
        $("btn-opt-cancel").click();
        await waitFor(() => T.hidden("outlook-options-modal"), 3000, "Options closed");
        if (T.visible("backstage")) await closeBackstage();
      },
    ],
    [
      "Junk E-mail Options (from Backstage) add blocked sender & save; Clean Junk Now none/all/run",
      async () => {
        await openBackstage("security");
        $("btn-open-junk-options").click();
        await waitFor(() => T.visible("junk-options-modal"), 5000, "Junk Options modal open");
        document.querySelector('.jo-tab[data-jo-tab="blocked_senders"]').click();
        await waitFor(() => $("jo-list-select").options.length >= 2, 4000, "Blocked senders list populated");
        window.__OO_MOCK_PROMPT("spammer@bad.xyz");
        $("btn-jo-add").click();
        await waitFor(() => Array.from($("jo-list-select").options).some((o) => o.value === "spammer@bad.xyz"), 4000, "Added spammer@bad.xyz");
        const jo = await T.expectIpc("save_junk_options", () => $("btn-jo-save").click());
        assert(JSON.stringify(jo.args).includes("spammer@bad.xyz"), "Saved junk lists missing new blocked sender");
        await waitFor(() => T.hidden("junk-options-modal"), 3000, "Junk Options closed after Save");

        $("btn-clean-junk-now").click();
        await waitFor(() => document.querySelectorAll("#cj-list .cj-row").length === 2, 5000, "2 Clean Junk preview items");
        $("btn-cj-none").click();
        await waitFor(() => $("btn-cj-run").disabled, 2000, "Clean disabled with 0 selected");
        $("btn-cj-all").click();
        await waitFor(() => !$("btn-cj-run").disabled, 2000, "Clean enabled with all selected");
        const clean = await T.expectIpc("execute_clean_junk", () => $("btn-cj-run").click());
        assert(clean.args.msgNids.length === 2, `Expected 2 cleaned nids, got ${clean.args.msgNids.length}`);
        await closeBackstage();
      },
    ],
    [
      "Move to Folder via Ctrl+Shift+V: drag modal, filter, move removes row from Inbox; Escape closes a modal",
      async () => {
        const nid = await selectRow("Q4 Budget Proposal");
        T.key("V", { ctrlKey: true, shiftKey: true });
        await waitFor(() => T.visible("move-copy-modal"), 4000, () => `Move/Copy modal opened by Ctrl+Shift+V (open modals: ${Array.from(document.querySelectorAll(".modal-overlay:not(.hidden), [id$='-modal']:not(.hidden)")).map((m) => m.id).join(",") || "none"}; active=${document.activeElement?.tagName}#${document.activeElement?.id}; ipc tail: ${window.__OO_IPC_LOG.slice(-5).map((x) => x.cmd).join(",")}; snap=${JSON.stringify(window.OO.getDialogSnapshot?.()).slice(0, 400)})`);

        const card = document.querySelector("#move-copy-modal .modal-card");
        const hdr = card.querySelector(".modal-header");
        hdr.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: 200, clientY: 150 }));
        window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: 245, clientY: 175 }));
        window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: 245, clientY: 175 }));
        assert(card.style.transform.includes("translate("), `Expected drag transform, got "${card.style.transform}"`);

        T.setInput("mc-filter", "Projects");
        const projNode = await waitFor(
          () => Array.from(document.querySelectorAll("#mc-tree .mc-node:not(.mc-root)")).find((el) => el.textContent.includes("Projects")),
          3000,
          "Projects folder in filtered Move tree"
        );
        projNode.click();
        await waitFor(() => !$("btn-mc-ok").disabled, 2000, "Move button enabled");
        const mv = await T.expectIpc("transfer_messages", () => $("btn-mc-ok").click(), () => true, 5000);
        assert(mv.args.destFolderNid === 107, `Moved to folder ${mv.args.destFolderNid}, expected Projects (107)`);
        assert(!mv.args.isCopy, "Ctrl+Shift+V should move, not copy");
        assert((mv.args.msgNids || []).includes(nid), `Moved nids ${JSON.stringify(mv.args.msgNids)} missing ${nid}`);
        await waitFor(() => T.hidden("move-copy-modal"), 3000, "Move modal closed");
        await waitFor(() => !T.rowSubjects().some((s) => s.includes("Q4 Budget Proposal")), 4000, "Moved message gone from Inbox list");

        await openAccountSettingsFromRibbon();
        T.key("Escape");
        await waitFor(() => T.hidden("account-settings-modal"), 3000, "Escape closed Account Settings");
      },
    ],
    [
      "People: phone-only contact Meeting button enabled & prefills New Meeting; Escape closes editor",
      async () => {
        document.querySelector('.rail-btn[data-view="people"]').click();
        await waitFor(() => document.querySelectorAll("#ppl-list-body .ppl-row").length >= 3, 6000, "3 contacts in People list");
        const bobRow = T.rows("#ppl-list-body .ppl-row").find((el) => el.textContent.includes("Bob PhoneOnly"));
        assert(bobRow, "Bob PhoneOnly contact row not found");
        bobRow.click();
        await waitFor(() => T.text("ppl-detail-body").includes("Bob PhoneOnly"), 4000, "Bob PhoneOnly details rendered");
        const ribBtn = $("rib-ppl-meeting");
        const cardBtn = $("ppl-act-meeting");
        assert(ribBtn && !ribBtn.disabled, "Ribbon Meeting button should be enabled for phone-only contact");
        assert(cardBtn && !cardBtn.disabled, "Card Meeting button should be enabled for phone-only contact");
        cardBtn.click();
        await waitFor(() => T.visible("cal-editor-modal"), 5000, "Calendar New Meeting modal open");
        const subjVal = $("cal-ed-subject")?.value || "";
        assert(subjVal === "Meeting with Bob PhoneOnly", `Expected "Meeting with Bob PhoneOnly", got "${subjVal}"`);
        T.key("Escape");
        await waitFor(() => T.hidden("cal-editor-modal"), 3000, "Escape closed the meeting editor");
        document.querySelector('.rail-btn[data-view="mail"]').click();
        await waitFor(() => T.visible("message-list") && T.rows().length >= 1, 4000, "Back in Mail view");
      },
    ],
    [
      "Mail shell: filter tabs, density, search, plain text, zoom in/out/reset, theme, About, Verify PST",
      async () => {
        $("filter-tab-unread").click();
        await waitFor(() => T.rows().length === 2, 4000, "Unread filter 2 rows");
        assert(T.rowSubjects().some((s) => s.includes("Weekly Design Review")), `Unread filter shows wrong rows: ${T.rowSubjects()}`);
        $("filter-tab-all").click();
        await waitFor(() => T.rows().length === 3, 4000, "All filter 3 rows");

        await T.ribbon("view");
        $("rib-density-compact").click();
        await waitFor(() => $("message-list").classList.contains("compact-mode"), 4000, "Compact mode");
        $("rib-density-grid").click();
        await waitFor(() => !$("message-list").classList.contains("compact-mode"), 4000, "Grid mode");

        T.setInput("search-input", "Rust 1.90");
        $("btn-search-go").click();
        await waitFor(() => T.rows().length === 1 && T.rowSubjects()[0].includes("Rust 1.90"), 4000, "Search finds 1 result");
        $("btn-search-clear").click();
        await waitFor(() => T.rows().length === 3, 4000, "Cleared search restores 3 rows");
        assert(($("search-input").value || "") === "", "Search box not cleared");

        T.rows()[0].click();
        await waitFor(() => T.visible("reader-frame"), 4000, "Reading pane HTML frame visible");
        $("btn-toggle-plaintext").click();
        await waitFor(() => T.visible("reader-plaintext"), 2000, "Plain text pane visible");
        $("btn-toggle-plaintext").click();
        await waitFor(() => T.hidden("reader-plaintext"), 2000, "Plain text pane hidden again");

        $("btn-zoom-in").click();
        await waitFor(() => T.text("reader-zoom-pct") === "110%", 2000, "Zoom 110%");
        $("btn-zoom-out").click();
        $("btn-zoom-out").click();
        await waitFor(() => T.text("reader-zoom-pct") === "90%", 2000, () => `Zoom 90% (got ${T.text("reader-zoom-pct")})`);
        $("reader-zoom-pct").click();
        await waitFor(() => T.text("reader-zoom-pct") === "100%", 2000, "Zoom reset 100%");

        await T.expectIpc("update_ui_state", () => $("btn-theme-top").click(), (a) => a.patch?.theme === "dark");
        await waitFor(() => document.documentElement.getAttribute("data-theme") === "dark", 2000, "Dark theme applied");
        $("btn-theme-top").click();
        await waitFor(() => !document.documentElement.hasAttribute("data-theme"), 2000, "Light theme restored");

        await T.ribbon("help");
        $("rib-about").click();
        await waitFor(() => T.visible("about-modal"), 4000, "About modal open");
        assert(T.text("about-version-line") === "Version 0.1.43 (Rev 68)", `About header "${T.text("about-version-line")}"`);
        // Every detail row is filled from get_env_info (null Linux fields must not blank them).
        const about = { "about-ver": "0.1.43", "about-rev": "Rev 68", "about-time": "2026-12-13 23:10 UTC",
          "about-openpst": "openpst-rs 0.1.43 (Rust engine)", "about-platform": "windows / x86_64", "about-session": "native" };
        for (const [id, want] of Object.entries(about)) {
          assert(T.text(id) === want, `About ${id}: "${T.text(id)}", expected "${want}"`);
        }
        $("btn-about-ok").click();
        await waitFor(() => T.hidden("about-modal"), 2000, "About closed");

        // Message Properties with a null sent time (as for a draft) still opens and fills in.
        T.rows()[0].click();
        await waitFor(() => T.visible("reader-frame"), 4000, "Message open for Properties");
        $("btn-reader-more").click();
        const propItem = [...document.querySelectorAll("#popup-menu .popup-menu-item")].find((b) => b.textContent.includes("Message Properties"));
        assert(propItem, "More menu has Message Properties");
        await T.expectIpc("get_message_properties", () => propItem.click());
        await waitFor(() => T.visible("props-modal") && T.text("props-title") === "Message Properties", 4000, "Message Properties open");
        assert(T.text("props-table").includes("carol@example.org"), `Properties rows missing (got "${T.text("props-table").slice(0, 120)}")`);
        $("btn-props-ok").click();
        await waitFor(() => T.hidden("props-modal"), 2000, "Properties closed");

        await T.ribbon("folder");
        await T.expectIpc("check_pst_health", () => $("rib-verify-pst").click());
        await waitFor(() => T.visible("props-modal"), 4000, "PST Integrity report modal open");
        assert(T.text("props-headers").includes("opst_verify"), "PST Integrity modal missing opst_verify output");
        $("btn-props-ok").click();
        await waitFor(() => T.hidden("props-modal"), 2000, "Integrity modal closed");
      },
    ],
    [
      "Columns: drag a divider to resize, drag a header to reorder (rows follow), click still sorts, right-click resets",
      async () => {
        const hdr = (k) => document.querySelector(`#msg-col-header .msg-col-btn[data-col-sort="${k}"]`);
        const box = (el) => el.getBoundingClientRect();
        const ptr = (type, el, x) => el.dispatchEvent(new PointerEvent(type, {
          bubbles: true, cancelable: true, clientX: x, clientY: box(hdr("sender")).top + 8, button: 0, pointerId: 1, isPrimary: true,
        }));
        const drag = (el, x0, x1) => { ptr("pointerdown", el, x0); ptr("pointermove", document, (x0 + x1) / 2); ptr("pointermove", document, x1); ptr("pointerup", document, x1); };
        const row = () => T.rows()[0];
        await waitFor(() => T.visible("msg-col-header") && T.rows().length > 0, 4000, "Grid list with rows");

        // Resize From by dragging its right-edge divider 60px.
        const from = hdr("sender");
        const w0 = box(from).width;
        const handle = from.querySelector(".col-resizer");
        assert(handle, "From header has a resize divider");
        const hx = box(handle).left + 3;
        const rs = await T.expectIpc("update_ui_state", () => drag(handle, hx, hx + 60), (a) => a.patch?.list_column_widths?.sender);
        assert(Math.abs(box(from).width - (w0 + 60)) <= 2, `From width ${box(from).width}, expected ~${w0 + 60}`);
        assert(Math.abs(rs.args.patch.list_column_widths.sender - (w0 + 60)) <= 2, "Saved width matches");
        assert(Math.abs(box(row().querySelector(".col-from")).width - box(from).width) <= 2, "Row From cell follows the header width");
        // The click that ends a resize must not sort.
        await T.expectNoIpc("update_ui_state", () => from.click(), 200);

        // Drag Size onto the left half of From: Size moves before From, in the header and in every row.
        const size = hdr("size");
        const sx = box(size).left + box(size).width / 2;
        const fx = box(from).left + 6;
        const ro = await T.expectIpc("update_ui_state", () => drag(size, sx, fx), (a) => Array.isArray(a.patch?.list_columns));
        assert(ro.args.patch.list_columns.join().startsWith("size,sender,subject,folder,date,"), `Saved order ${ro.args.patch.list_columns}`);
        assert(box(size).right <= box(from).left + 1, "Size header now left of From");
        assert(box(row().querySelector(".col-size")).right <= box(row().querySelector(".col-from")).left + 1, "Row Size cell now left of From");
        assert(!document.querySelector(".msg-col-btn.col-dragging, .msg-col-btn.drop-before, .msg-col-btn.drop-after"), "Drag marks cleared");

        // Once the drag's click window has passed, a plain click sorts again.
        await new Promise((r) => setTimeout(r, 350)); // the 300 ms window after a drag, by design
        await T.expectIpc("update_ui_state", () => hdr("subject").click(), (a) => a.patch?.sort_field === "subject");
        await T.expectIpc("update_ui_state", () => hdr("date").click(), (a) => a.patch?.sort_field === "date" && a.patch?.sort_dir === "desc");

        // Right-click the header: Reset Columns restores the default order and widths.
        hdr("subject").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 300, clientY: 100 }));
        const reset = [...document.querySelectorAll("#popup-menu .popup-menu-item")].find((b) => b.textContent === "Reset Columns");
        assert(reset && !reset.disabled, "Header menu offers Reset Columns");
        const rr = await T.expectIpc("update_ui_state", () => reset.click(), (a) => Array.isArray(a.patch?.list_columns));
        assert(rr.args.patch.list_columns.length === 0 && Object.keys(rr.args.patch.list_column_widths).length === 0, "Reset saves empty order and widths");
        assert(box(hdr("size")).left > box(hdr("sender")).left, "Size back on the right");
        assert(Math.abs(box(hdr("sender")).width - w0) <= 2, `From width back to ${w0} (got ${box(hdr("sender")).width})`);
      },
    ],
    [
      "Field Chooser: View ribbon opens it; add To / Sent / Importance, remove Size; cells fill; new column sorts; header menu removes; Esc; Reset",
      async () => {
        const hdr = (k) => document.querySelector(`#msg-col-header .msg-col-btn[data-col-sort="${k}"]`);
        const shown = (el) => !!el && el.offsetWidth > 0;
        const cb = (k) => document.querySelector(`#fc-list input[data-fc-key="${k}"]`);
        const q4 = () => T.rows().find((r) => r.textContent.includes("Rust 1.90"));
        const openChooser = async () => {
          await T.ribbon("view");
          $("rib-field-chooser").click();
          await waitFor(() => T.visible("field-chooser-modal"), 3000, "Field Chooser open");
        };
        await waitFor(() => q4() && T.rows().length >= 2, 4000, () => `Rust 1.90 row listed (rows: ${T.rowSubjects().join(" | ")})`);
        assert(!shown(hdr("to")) && !shown(q4().querySelector(".col-to")), "To is hidden by default");

        await openChooser();
        assert(document.querySelectorAll("#fc-list input").length === 10, "10 fields (In Folder is automatic)");
        assert(cb("subject").checked && cb("subject").disabled, "Subject is always on");
        assert(cb("sender").checked && cb("date").checked && cb("size").checked && !cb("to").checked, "Default fields ticked");
        cb("to").checked = true;
        cb("sent").checked = true;
        cb("importance").checked = true;
        cb("size").checked = false;
        const ok = await T.expectIpc("update_ui_state", () => $("btn-fc-ok").click(), (a) => Array.isArray(a.patch?.list_visible_columns));
        assert(ok.args.patch.list_visible_columns.join() === "sender,subject,folder,date,to,sent,importance",
          `Saved fields ${ok.args.patch.list_visible_columns}`);
        await waitFor(() => T.hidden("field-chooser-modal"), 2000, "Field Chooser closed on OK");

        // Header and every row follow without a reload.
        assert(shown(hdr("to")) && shown(hdr("sent")) && shown(hdr("importance")) && !shown(hdr("size")), "Header shows the chosen columns");
        const row = q4();
        assert(row.querySelector(".col-to").textContent === "Rust Users", "To cell filled");
        assert(row.querySelector(".col-sent").textContent === "12/8/2026 6:14 PM", "Sent cell filled");
        const imp = row.querySelector(".col-importance");
        assert(imp.textContent === "↓" && imp.classList.contains("imp-low"), "Low importance shows a blue down arrow");
        assert(!shown(row.querySelector(".col-size")), "Size cell hidden");
        const lefts = (k, cls) => [row.querySelector(cls).getBoundingClientRect().left, hdr(k).getBoundingClientRect().left];
        const [tl, th] = lefts("to", ".col-to"), [fl, fh] = lefts("sender", ".col-from");
        // Rows carry a 3px unread/selection border, so compare each column's offset with From's.
        assert(Math.abs((tl - th) - (fl - fh)) <= 2, `To cell lines up with its header (to ${tl}/${th}, from ${fl}/${fh})`);

        // A Field Chooser column sorts like any other.
        await T.expectIpc("update_ui_state", () => hdr("importance").click(), (a) => a.patch?.sort_field === "importance" && a.patch?.sort_dir === "desc");
        await waitFor(() => T.rows().at(-1)?.textContent.includes("Rust 1.90"), 3000, "Low importance last when sorted high to low");
        await T.expectIpc("update_ui_state", () => hdr("importance").click(), (a) => a.patch?.sort_field === "importance" && a.patch?.sort_dir === "asc");
        await waitFor(() => T.rows()[0]?.textContent.includes("Rust 1.90"), 3000, "Low importance first when reversed");
        await T.expectIpc("update_ui_state", () => hdr("date").click(), (a) => a.patch?.sort_field === "date");

        // Right-click a header: Remove "To" Column.
        hdr("to").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 300, clientY: 100 }));
        const rm = [...document.querySelectorAll("#popup-menu .popup-menu-item")].find((b) => b.textContent === 'Remove "To" Column');
        assert(rm, "Header menu offers Remove \"To\" Column");
        assert([...document.querySelectorAll("#popup-menu .popup-menu-item")].some((b) => b.textContent === "Field Chooser…"), "Header menu offers Field Chooser…");
        const rmIpc = await T.expectIpc("update_ui_state", () => rm.click(), (a) => Array.isArray(a.patch?.list_visible_columns));
        assert(!rmIpc.args.patch.list_visible_columns.includes("to"), "To removed from saved fields");
        assert(!shown(hdr("to")) && shown(hdr("sent")), "To hidden, Sent still shown");

        // Esc closes without saving.
        await openChooser();
        await T.expectNoIpc("update_ui_state", () => T.key("Escape"), 300);
        assert(T.hidden("field-chooser-modal"), "Esc closes the Field Chooser");

        // Reset puts the default fields back.
        await openChooser();
        $("btn-fc-reset").click();
        assert(cb("size").checked && !cb("sent").checked && !cb("importance").checked, "Reset ticks the defaults");
        const rs = await T.expectIpc("update_ui_state", () => $("btn-fc-ok").click(), (a) => Array.isArray(a.patch?.list_visible_columns));
        assert(rs.args.patch.list_visible_columns.length === 0, "Default set saved as no choice");
        assert(shown(hdr("size")) && !shown(hdr("sent")) && !shown(hdr("importance")), "Default columns back");
      },
    ],
    [
      "Reading pane links: clicking a link (or text inside it) opens it in the browser; mailto opens Compose",
      async () => {
        const row = T.rows().find((r) => r.textContent.includes("Rust 1.90"));
        row.click();
        const frame = $("reader-frame");
        const link = (id) => frame.contentDocument && frame.contentDocument.getElementById(id);
        await waitFor(() => link("rel-notes"), 4000, "Message with links loaded in the reading pane");
        const ext = await T.expectIpc("open_external_url", () => link("rel-notes").querySelector("span").click());
        assert(ext.args.url === "https://blog.rust-lang.org/releases/1.90", `Opened ${ext.args.url}`);
        const comp = await T.expectIpc("open_compose_window", () => link("mail-team").click());
        assert(comp.args.toEmail === "news@rust-lang.org" || comp.args.to_email === "news@rust-lang.org", `Compose args ${JSON.stringify(comp.args)}`);
      },
    ],
    [
      "Add Junk Keyword: message right-click prefills sender name / address / @domain, edit, Add saves, Esc and empty input",
      async () => {
        const rustRow = () => T.rows().find((r) => r.textContent.includes("Rust 1.90"));
        const openFromMenu = async () => {
          rustRow().dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 300, clientY: 200 }));
          const item = [...document.querySelectorAll("#popup-menu .popup-menu-item")].find((b) => b.textContent === "Junk: Add Junk Keyword…");
          assert(item && !item.disabled, "Message menu offers Junk: Add Junk Keyword…");
          item.click();
          await waitFor(() => T.visible("add-junk-keyword-modal"), 2000, "Add Junk Keyword dialog open");
        };
        await openFromMenu();
        assert($("ajk-phrases").value === ["Rust Team", "news@rust-lang.org", "@rust-lang.org"].join("\n"), `Prefill was ${JSON.stringify($("ajk-phrases").value)}`);

        // Esc closes without saving.
        await T.expectNoIpc("add_junk_keywords", () => T.key("Escape"), 300);
        assert(T.hidden("add-junk-keyword-modal"), "Esc closes the dialog");

        // Empty input is refused with a message.
        await openFromMenu();
        T.setInput("ajk-phrases", ["  ", " "].join("\n"));
        await T.expectNoIpc("add_junk_keywords", () => $("btn-ajk-add").click(), 300);
        assert(T.text("ajk-status").includes("at least one"), "Empty input explains itself");

        // Edited lines are what gets saved.
        T.setInput("ajk-phrases", ["@rust-lang.org", "  Weekly Promo  ", ""].join("\n"));
        const add = await T.expectIpc("add_junk_keywords", () => $("btn-ajk-add").click());
        assert(JSON.stringify(add.args.phrases) === JSON.stringify(["@rust-lang.org", "Weekly Promo"]), `Sent ${JSON.stringify(add.args.phrases)}`);
        await waitFor(() => T.hidden("add-junk-keyword-modal"), 2000, "Dialog closes after Add");
        await waitFor(() => T.text("status-left").includes("Added 2 junk keywords"), 2000, "Status reports the keywords added");
      },
    ],
    [
      "Daily driver mail: new PST, new folder, copy across stores (source kept), Junk infobar delete, F9",
      async () => {
        await openAccountSettingsFromRibbon();
        await asTab("datafiles", () => document.querySelectorAll("#as-df-table tbody tr").length === 3, "3 initial data files");
        await T.expectIpc("create_new_pst", () => $("as-df-new").click());
        await waitFor(() => document.querySelectorAll("#as-df-table tbody tr").length === 4, 5000, "4 data files after New PST");
        $("btn-as-close").click();
        await waitFor(() => T.hidden("account-settings-modal"), 3000, "Account Settings closed");
        await waitFor(() => T.text("folder-tree").includes("Archive.pst") || T.text("folder-tree").includes("NewArchive_"), 5000, "New PST in folder tree");

        const inboxNode = T.folderRow(MS, "Inbox");
        assert(inboxNode, "Hotmail Inbox folder node missing");
        inboxNode.click();
        await waitFor(() => T.rows().length === 3, 5000, "Hotmail Inbox rows");

        window.__OO_MOCK_PROMPT("Daily Subfolder");
        await T.ribbon("folder");
        const cf = await T.expectIpc("create_folder", () => $("rib-new-folder").click());
        assert(cf.args.name === "Daily Subfolder" && cf.args.storeId === MS, `Bad create_folder args: ${JSON.stringify(cf.args)}`);
        await waitFor(() => T.text("folder-tree").includes("Daily Subfolder"), 4000, "Daily Subfolder in folder tree");

        // Open Copy to Folder modal via the real Outlook keyboard shortcut (Ctrl+Shift+Y).
        await selectRow("Q4 Budget Proposal");
        const srcSubject = "Q4 Budget Proposal";
        T.key("Y", { ctrlKey: true, shiftKey: true });
        await waitFor(() => T.visible("move-copy-modal"), 4000, "Copy modal via Ctrl+Shift+Y");
        const mcNodes = Array.from(document.querySelectorAll("#mc-tree .mc-node"));
        const archRootIdx = mcNodes.findIndex((el) => el.classList.contains("mc-root") && /Archive\.pst|NewArchive_/.test(el.textContent));
        const archInbox = archRootIdx >= 0
          ? mcNodes.slice(archRootIdx + 1).find((el) => !el.classList.contains("mc-root") && el.textContent.includes("Inbox"))
          : null;
        assert(archInbox, "New PST Inbox missing from Copy modal");
        archInbox.click();
        const cp = await T.expectIpc("transfer_messages", () => $("btn-mc-ok").click());
        assert(cp.args.isCopy === true, "Copy modal sent a move");
        await waitFor(() => T.hidden("move-copy-modal"), 4000, "Copy modal closed");

        const treeArchInbox = T.folderRow(/Archive\.pst|NewArchive_/, "Inbox");
        assert(treeArchInbox, "New PST Inbox missing in folder tree");
        treeArchInbox.click();
        await waitFor(() => T.rows().length === 1, 5000, "Copied message visible in new PST Inbox");
        T.folderRow(MS, "Inbox").click();
        await waitFor(() => T.rows().length === 3, 5000, "Hotmail Inbox still has 3 rows after copy");
        assert(T.rowSubjects().some((s) => s.includes(srcSubject.trim().slice(0, 12))), "Source message missing after Copy");

        const junkNode = T.folderRow(MS, "Junk Email");
        assert(junkNode, "Junk Email folder missing");
        junkNode.click();
        await waitFor(() => T.rows().length === 2, 5000, "2 rows in Junk Email");
        await waitFor(() => T.visible("spam-infobar"), 5000, "Junk Cleaner infobar visible");
        // Reading a flagged message unticks it (plain click = this row only),
        // but the bar's buttons still act on every flagged message.
        T.rows()[0].click();
        await waitFor(() => !document.querySelector(".msg-row.checked-row"), 3000, "Plain click unticks the flagged rows");
        assert(T.visible("spam-infobar") && /highlighted/.test(T.text("spam-infobar-text")),
          `Infobar should explain highlighted rows (got "${T.text("spam-infobar-text")}")`);
        const del = await T.expectIpc("delete_messages", () => $("btn-spam-delete").click(), (a) => a.storeId === MS);
        assert([1401, 1402].every((n) => (del.args.msgNids || []).includes(n)), `Infobar deleted ${JSON.stringify(del.args.msgNids)}`);
        await waitFor(() => T.rows().length === 0, 5000, () => `Junk rows removed after delete (still ${T.rows().length})`);
        await waitFor(() => T.hidden("spam-infobar"), 3000, "Infobar hidden after delete");

        T.folderRow(MS, "Inbox").click();
        await waitFor(() => T.rows().length === 3, 5000, "Back in Inbox");
        // F9 = Send/Receive All: one sync_account per connected account, in sequence.
        const before = T.count("sync_account");
        T.key("F9");
        await waitFor(() => T.count("sync_account") >= before + 2, 5000, "F9 synced both accounts");
        const synced = T.calls("sync_account").slice(before).map((c) => c.args.accountId).sort();
        assert(JSON.stringify(synced) === JSON.stringify(["acct-gg-1", "acct-ms-1"]), `F9 synced ${JSON.stringify(synced)}`);
        await waitFor(() => !T.text("status-sync").includes("Syncing"), 5000, () => `Sync finished (status: ${T.text("status-sync")})`);
      },
    ],
    [
      "Triage: Reply / Reply All / Forward / Popout target the selection; Ctrl+Q, Ctrl+U, Flag; Delete key removes row",
      async () => {
        const nid = await selectRow("Weekly Design Review");
        const forSel = (a) => JSON.stringify(a).includes(String(nid));
        await T.expectIpc("open_compose_window", () => $("btn-reply").click(), (a) => a.mode === "reply" && forSel(a));
        await T.expectIpc("open_compose_window", () => $("btn-reply-all").click(), (a) => a.mode === "reply_all" && forSel(a));
        await T.expectIpc("open_compose_window", () => $("btn-forward").click(), (a) => a.mode === "forward" && forSel(a));
        await T.expectIpc("open_message_window", () => $("btn-open-popout").click(), forSel);

        await T.expectIpc("set_message_state", () => T.key("q", { ctrlKey: true }), (a) => a.read === true && a.msgNids?.includes(nid));
        await T.expectIpc("set_message_state", () => T.key("u", { ctrlKey: true }), (a) => a.read === false && a.msgNids?.includes(nid));
        await T.ribbon("home");
        await T.expectIpc("set_message_state", () => $("rib-flag").click(), (a) => a.flag === 2 && a.msgNids?.includes(nid));

        const del = await T.expectIpc("delete_messages", () => T.key("Delete"), (a) => a.msgNids?.includes(nid));
        assert(!del.args.permanent, "Delete key in Inbox must not permanently delete");
        await waitFor(() => !T.rowSubjects().some((s) => s.includes("Weekly Design Review")), 4000, "Deleted row gone from list");
        await waitFor(() => T.text("hdr-subject").includes("Rust 1.90"), 4000, () => `Selection moved to neighbour (reading pane: ${T.text("hdr-subject")})`);
      },
    ],
    [
      "Calendar & People: New Appointment saves, New Contact saves and renders, Contact Photo upload",
      async () => {
        document.querySelector('.rail-btn[data-view="calendar"]').click();
        await waitFor(() => T.visible("view-calendar"), 5000, "Calendar view");
        $("rib-cal-new-appt").click();
        await waitFor(() => T.visible("cal-editor-modal"), 4000, "New Appt modal");
        T.setInput("cal-ed-subject", "Daily Driver Check-In");
        const ev = await T.expectIpc("save_calendar_event_form", () => $("btn-cal-ed-save").click());
        assert(JSON.stringify(ev.args).includes("Daily Driver Check-In"), `Saved event missing subject: ${JSON.stringify(ev.args)}`);
        await waitFor(() => T.hidden("cal-editor-modal"), 4000, "Appt modal closed");

        document.querySelector('.rail-btn[data-view="people"]').click();
        await waitFor(() => T.visible("view-people"), 5000, "People view");
        $("rib-ppl-new").click();
        await waitFor(() => $("ppl-ed-display") && $("ppl-ed-display").offsetParent !== null, 4000, "New Contact modal");
        T.setInput("ppl-ed-display", "Diana DailyDriver");
        T.setInput("ppl-ed-email1", "diana@daily.example");
        const saveContactBtn = Array.from(document.querySelectorAll(".ppl-ed-card button")).find((b) => b.textContent.includes("Save"));
        assert(saveContactBtn, "Save contact button missing");
        const sc = await T.expectIpc("save_contact", () => saveContactBtn.click());
        assert(JSON.stringify(sc.args).includes("diana@daily.example"), `save_contact missing email: ${JSON.stringify(sc.args)}`);
        await waitFor(() => T.text("ppl-list-body").includes("Diana DailyDriver"), 5000, "Diana in People list");
        await waitFor(() => $("ppl-act-photo"), 4000, "Contact Photo button");
        await T.expectIpc("upload_contact_photo", () => $("ppl-act-photo").click());
      },
    ],
    [
      "Backend -> UI events: sync-status (incl. offline), reminders-updated, open-calendar-date, store-updated",
      async () => {
        // Switch back to Mail first so view transitions are observable
        document.querySelector('.rail-btn[data-view="mail"]').click();
        await waitFor(() => T.visible("view-mail"), 4000, "Mail view restored");

        await window.__OO_EMIT("sync-status", "⚠ Offline — unable to reach mail server");
        await waitFor(() => T.text("status-sync").includes("Offline"), 3000, () => `Offline status (got "${T.text("status-sync")}")`);
        await window.__OO_EMIT("sync-status", "✓ Up to date");
        await waitFor(() => T.text("status-sync").includes("Up to date"), 3000, "Up to date status");

        await window.__OO_EMIT("reminders-updated", [{ event_id: "r1" }, { event_id: "r2" }]);
        await waitFor(() => T.visible("status-reminders-btn") && T.text("status-reminders-btn").includes("2"), 3000, "Reminders badge shows 2");
        await window.__OO_EMIT("reminders-updated", []);
        await waitFor(() => T.hidden("status-reminders-btn"), 3000, "Reminders badge hides when empty");

        await window.__OO_EMIT("open-calendar-date", "2026-12-15T10:00:00Z");
        await waitFor(() => T.visible("view-calendar"), 4000, "open-calendar-date switches to Calendar");
        document.querySelector('.rail-btn[data-view="mail"]').click();
        await waitFor(() => T.visible("view-mail"), 4000, "Back to Mail");

        await T.expectIpc("list_mounted_stores", () => window.__OO_EMIT("store-updated", 0));
      },
    ],
    [
      "Closure-leak & re-render stability: 30 rapid list refreshes keep single-fire row listeners and zero WASM errors",
      async () => {
        for (let i = 0; i < 15; i++) {
          $("filter-tab-unread").click();
          await waitFor(() => $("filter-tab-unread").classList.contains("active"), 2000, "Unread tab active");
          $("filter-tab-all").click();
          await waitFor(() => $("filter-tab-all").classList.contains("active"), 2000, "All tab active");
        }
        await waitFor(() => T.rows().length >= 1, 3000, "Rows rendered after rapid toggles");
        const beforeReads = T.count("read_message");
        T.rows()[0].click();
        await waitFor(() => T.count("read_message") >= beforeReads + 1, 3000, "Row click fires read_message");
        await new Promise((r) => setTimeout(r, 80));
        assert(
          T.count("read_message") === beforeReads + 1,
          `Expected exactly 1 read_message after 30 re-renders, got ${T.count("read_message") - beforeReads}`
        );
      },
    ],
    [
      "Folder Pane: Normal / Condensed / Off via header toggle and View ribbon menu",
      async () => {
        const pane = $("pane-folders");
        const normalW = pane.getBoundingClientRect().width;
        assert(normalW >= 150, `Expected normal folder pane width >= 150px, got ${normalW}`);
        assert(T.text("btn-folders-collapse").trim() === "«", "Normal collapse button shows «");

        // Header « button condenses the Folder Pane without hiding it.
        await T.expectIpc("update_ui_state", () => $("btn-folders-collapse").click(), (a) => a.patch?.folder_pane_mode === "condensed");
        assert(pane.classList.contains("condensed") && !pane.classList.contains("hidden"), "Folder pane is condensed and visible");
        const condW = pane.getBoundingClientRect().width;
        assert(condW <= 122 && condW < normalW, `Condensed width ${condW}px should be ~120px and < ${normalW}px`);
        assert(T.text("btn-folders-collapse").trim() === "»", "Condensed expand button shows »");
        assert($("rib-toggle-folders").classList.contains("active-toggle"), "Ribbon button stays active in condensed mode");

        // Folders remain clickable while condensed.
        const sentNode = T.folderRow(MS, "Sent Items");
        assert(sentNode, "Sent Items visible in condensed pane");
        sentNode.click();
        await waitFor(() => T.folderRow(MS, "Sent Items")?.classList.contains("active"), 3000, "Clicked Sent Items in condensed pane");

        // Header » button expands back to Normal.
        await T.expectIpc("update_ui_state", () => $("btn-folders-collapse").click(), (a) => a.patch?.folder_pane_mode === "normal");
        assert(!pane.classList.contains("condensed"), "Expanded back to normal");
        assert(Math.abs(pane.getBoundingClientRect().width - normalW) <= 2, "Restored original folder pane width");

        // View -> Folder Pane ▾ menu switches to Condensed, Off (Hide), and Normal.
        const pickMode = async (label, expectedMode) => {
          await T.ribbon("view");
          $("rib-toggle-folders").click();
          const item = await waitFor(
            () => [...document.querySelectorAll("#popup-menu .popup-menu-item")].find((b) => b.textContent.includes(label)),
            2000,
            `Folder Pane menu item "${label}"`
          );
          await T.expectIpc("update_ui_state", () => item.click(), (a) => a.patch?.folder_pane_mode === expectedMode);
        };
        await pickMode("Condensed", "condensed");
        assert(pane.classList.contains("condensed") && !pane.classList.contains("hidden"), "Menu switched to Condensed");
        await pickMode("Off (Hide)", "off");
        assert(pane.classList.contains("hidden"), "Menu hid Folder Pane");
        assert(!$("rib-toggle-folders").classList.contains("active-toggle"), "Ribbon button inactive when hidden");
        await pickMode("Normal", "normal");
        assert(!pane.classList.contains("hidden") && !pane.classList.contains("condensed"), "Menu restored Normal");
        assert($("rib-toggle-folders").classList.contains("active-toggle"), "Ribbon button active again");
      },
    ],
    [
      "Sync & Activity Log: clickable status-sync pill, auth-expired styling, live app-log events & Clear Log",
      async () => {
        // Live sync-status auth-expired event updates pill text & error styling.
        await window.__OO_EMIT("sync-status", "⚠ Sign-in expired (alice.work@gmail.com) — click for log");
        await waitFor(
          () => T.text("status-sync").includes("Sign-in expired") && $("status-sync").classList.contains("status-sync-err"),
          3000,
          "status-sync shows auth-expired error class"
        );

        // Clicking #status-sync opens Backstage -> Diagnostics & loads persisted log entries.
        await T.expectIpc("get_app_log", () => $("status-sync").click());
        await waitFor(() => T.visible("backstage") && T.visible("bs-diagnostics"), 3000, "Diagnostics opened via status-sync");
        await waitFor(
          () => T.text("diag-log-path").includes("openoutlook-rust.log") && T.text("diag-log").includes("invalid_grant"),
          3000,
          "Persisted startup error loaded into diag-log"
        );

        // Live backend app-log event appends immediately without refreshing.
        await window.__OO_EMIT("app-log", {
          ts: "2026-12-13 21:46:10",
          level: "ok",
          source: "sync",
          message: "Gmail synced 7 label(s) (changes): +2 new, 0 updated (184ms)",
        });
        await waitFor(
          () => T.text("diag-log").includes("Gmail synced 7 label(s)"),
          3000,
          "Live app-log event appended"
        );

        // Open Log Folder & Clear Log wire to backend IPC.
        await T.expectIpc("open_app_log_folder", () => $("bs-btn-open-log-folder").click());
        await T.expectIpc("clear_app_log", () => $("bs-btn-clear-log").click());
        await waitFor(() => T.text("diag-log").trim() === "", 3000, "diag-log cleared");

        // Close Backstage and verify Send/Receive -> Sync Log button also opens Diagnostics.
        $("btn-backstage-close").click();
        await waitFor(() => T.hidden("backstage"), 2000, "Backstage closed");
        await T.ribbon("send");
        await T.expectIpc("get_app_log", () => $("rib-sr-log").click());
        await waitFor(() => T.visible("bs-diagnostics"), 3000, "Diagnostics opened via Send/Receive Sync Log");
      },
    ],
    [
      "Expired Sign-In: shows Sign-in expired badge and one-click Sign In Again in Account Info & Account Settings",
      async () => {
        // Simulate backend marking the Gmail account's OAuth session expired and emitting account-auth-changed.
        window.__OO_SET_AUTH_EXPIRED("acct-gg-1", "Token refresh failed (HTTP 400): invalid_grant");
        await T.expectIpc("get_account_auth_states", () => window.__OO_EMIT("account-auth-changed", "acct-gg-1"));

        // Open File -> Account Information: drawer auto-opens and shows expired badge + one-click Sign In Again button.
        await openBackstage();
        await waitFor(() => T.visible("bs-manage-accounts-drawer"), 3000, "Connected accounts drawer auto-opened for expired account");
        const reauthBtn = await waitFor(
          () => document.querySelector('#accounts-list button[data-reauth-acct="acct-gg-1"]'),
          3000,
          "One-click Sign In Again button on expired Gmail card"
        );
        assert(reauthBtn.textContent.includes("Sign In Again"), `Expected Sign In Again button, got "${reauthBtn.textContent}"`);
        const expiredCard = reauthBtn.closest(".account-card");
        assert(expiredCard && expiredCard.classList.contains("account-card-expired"), "Expired card has .account-card-expired class");
        assert(expiredCard.textContent.includes("Sign-in expired"), "Expired card displays Sign-in expired badge");
        assert(T.text("bs-account-select").includes("Sign-in expired"), "Backstage account selector notes Sign-in expired");

        // Office Account also shows the Sign-in expired badge.
        await openBackstage("officeaccount");
        await waitFor(() => T.text("bs-office-users").includes("Sign-in expired"), 3000, "Office Account shows Sign-in expired");

        // Account Settings -> Email shows badge and switches Repair... to Sign In Again when Gmail row is selected.
        $("btn-backstage-close").click();
        await waitFor(() => T.hidden("backstage"), 2000, "Backstage closed");
        await T.ribbon("send");
        $("rib-account-settings").click();
        await waitFor(() => T.visible("account-settings-modal"), 4000, "Account Settings modal open");
        const gmailRow = await waitFor(
          () => [...document.querySelectorAll("#as-email-table tbody tr")].find((tr) => tr.textContent.includes("alice.work@gmail.com")),
          3000,
          "Gmail row in Account Settings"
        );
        assert(gmailRow.textContent.includes("Sign-in expired"), "Account Settings Email row displays Sign-in expired badge");
        gmailRow.click();
        await waitFor(() => T.text("as-email-repair").includes("Sign In Again"), 2000, "Repair button switches to Sign In Again for expired account");
        $("btn-as-x").click();
        await waitFor(() => T.hidden("account-settings-modal"), 2000, "Account Settings closed");

        // Clicking one-click Sign In Again in Account Information invokes start_oauth_signin with emailHint and clears expired state.
        await openBackstage();
        const reauthBtn2 = await waitFor(
          () => document.querySelector('#accounts-list button[data-reauth-acct="acct-gg-1"]'),
          3000,
          "Sign In Again button visible"
        );
        const call = await T.expectIpc(
          "start_oauth_signin",
          () => reauthBtn2.click(),
          (a) => a.provider === "google" && a.emailHint === "alice.work@gmail.com"
        );
        assert(call, "start_oauth_signin invoked with google + emailHint");
        await waitFor(
          () => !document.querySelector('#accounts-list button[data-reauth-acct="acct-gg-1"]'),
          4000,
          "Sign In Again button cleared after successful re-sign-in"
        );
      },
    ],
    [
      "Account Settings -> Data Files -> Remove: Cancel keeps PST, OK detaches PST via async confirm dialog",
      async () => {
        await openAccountSettingsFromRibbon();
        await asTab("datafiles", () => document.querySelectorAll("#as-df-table tbody tr").length === 3, "3 initial data files");
        const pstRow = document.querySelectorAll("#as-df-table tbody tr")[2];
        assert(pstRow, "PST archive row present in Data Files table");
        pstRow.click();
        await waitFor(() => !$("as-df-remove").disabled, 2000, "Remove button enabled for PST row");

        // Cancel keeps the PST mounted
        window.__OO_MOCK_CONFIRM(false);
        await T.expectNoIpc("detach_store", () => $("as-df-remove").click(), 400);
        assert(document.querySelectorAll("#as-df-table tbody tr").length === 3, "Cancelled Remove must keep PST");

        // Confirm detaches the PST and updates both Data Files table and folder tree
        window.__OO_MOCK_CONFIRM(true);
        const call = await T.expectIpc("detach_store", () => $("as-df-remove").click());
        assert(
          call.args.storeId === "pst:C:\\DummyArchives\\Archive_2025.pst",
          `detach_store called with wrong storeId: ${JSON.stringify(call.args)}`
        );
        await waitFor(() => document.querySelectorAll("#as-df-table tbody tr").length === 2, 4000, "PST row removed from Data Files");
        $("btn-as-close").click();
        await waitFor(() => T.hidden("account-settings-modal"), 2000, "Account Settings closed");
        await waitFor(() => !T.text("folder-tree").includes("Archive_2025"), 4000, "PST removed from folder tree");
      },
    ],
  ];

  window.__OO_RUN_SUITE(
    "index.html (Rust-WASM Mail Shell + Dialogs + People + Calendar)",
    isolatedTests.map(([name, fn]) => [
      name,
      async () => {
        await bootInbox();
        await fn();
      },
    ]),
    { isolate: true }
  );
});
