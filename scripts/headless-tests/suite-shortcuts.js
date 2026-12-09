// Keyboard-shortcut suite for index.html: every Outlook-standard key in the main window,
// pressed the way a user would, with the visible result or the exact IPC checked each time.
// Runs on a fresh mock state (its own page load), so it can delete, archive and junk freely.
window.addEventListener("load", () => {
  const waitFor = window.__OO_WAIT_FOR;
  const assert = window.__OO_ASSERT;
  const T = window.__OO_T;
  const $ = T.$;
  const MS = "acct:acct-ms-1";
  const ctrl = { ctrlKey: true };
  const ctrlShift = { ctrlKey: true, shiftKey: true };

  const selectRow = async (subject) => {
    const row = T.rows().find((r) => r.textContent.includes(subject));
    assert(row, `Row "${subject}" not in list: ${T.rowSubjects().join(" | ")}`);
    row.click();
    await waitFor(() => T.text("hdr-subject").includes(subject), 5000, `Reading pane shows "${subject}"`);
    return Number(row.dataset.msgNid);
  };
  const hasRow = (subject) => T.rowSubjects().some((s) => s.includes(subject));
  const blur = () => document.activeElement && document.activeElement.blur && document.activeElement.blur();
  const inMail = async () => {
    T.key("1", ctrl);
    await waitFor(() => T.visible("view-mail"), 4000, "Mail view (Ctrl+1)");
  };

  window.__OO_RUN_SUITE("index.html keyboard shortcuts (Outlook map)", [
    [
      "Boot into Inbox with 3 messages",
      async () => {
        await waitFor(() => window.OO && window.OOMainDialogs && window.OOPeople && window.OOCalendar, 10000, "WASM mounts");
        await waitFor(() => T.rows().length === 3, 5000, "3 Inbox rows");
      },
    ],
    [
      "Respond: Ctrl+R Reply, Ctrl+Shift+R Reply All, Ctrl+F Forward (not search), Ctrl+N / Ctrl+Shift+M new message",
      async () => {
        const nid = await selectRow("Q4 Budget Proposal");
        const forSel = (a) => a.sourceNid === nid || JSON.stringify(a).includes(String(nid));
        await T.expectIpc("open_compose_window", () => T.key("r", ctrl), (a) => a.mode === "reply" && forSel(a));
        // Shift turns the key into "R"; it must be Reply All, not a second plain Reply.
        await T.expectIpc("open_compose_window", () => T.key("R", ctrlShift), (a) => a.mode === "reply_all" && forSel(a));
        await T.expectIpc("open_compose_window", () => T.key("f", ctrl), (a) => a.mode === "forward" && forSel(a));
        assert(document.activeElement?.id !== "search-input", "Ctrl+F must forward, not focus search");
        await T.expectIpc("open_compose_window", () => T.key("n", ctrl), (a) => !a.mode && !a.sourceNid);
        await T.expectIpc("open_compose_window", () => T.key("M", ctrlShift), (a) => !a.mode && !a.sourceNid);
      },
    ],
    [
      "Search: Ctrl+E and F3 focus the search box; typing there does not trigger shortcuts",
      async () => {
        blur();
        T.key("e", ctrl);
        await waitFor(() => document.activeElement?.id === "search-input", 2000, "Ctrl+E focuses search");
        // Delete inside the search box edits text; it must not delete the selected message.
        await T.expectNoIpc("delete_messages", () => T.key("Delete", {}, $("search-input")));
        blur();
        T.key("F3");
        await waitFor(() => document.activeElement?.id === "search-input", 2000, "F3 focuses search");
        blur();
      },
    ],
    [
      "Open / print / save: Enter and Ctrl+O open the popout, Ctrl+P prints, F12 saves as .eml",
      async () => {
        const nid = await selectRow("Q4 Budget Proposal");
        const forSel = (a) => JSON.stringify(a).includes(String(nid));
        await T.expectIpc("open_message_window", () => T.key("Enter"), forSel);
        await T.expectIpc("open_message_window", () => T.key("o", ctrl), forSel);
        await T.expectIpc("__window_print__", () => T.key("p", ctrl));
        await T.expectIpc("export_message_eml", () => T.key("F12"), forSel);
      },
    ],
    [
      "Flag & navigation: Insert toggles the flag on and off; Home/End jump to first/last message",
      async () => {
        const nid = await selectRow("Q4 Budget Proposal");
        await T.expectIpc("set_message_state", () => T.key("Insert"), (a) => a.flag === 2 && a.msgNids?.includes(nid));
        // Insert toggles from the list's own state: wait until the refreshed row shows the flag.
        const rowOf = () => T.rows().find((r) => Number(r.dataset.msgNid) === nid);
        await waitFor(() => rowOf()?.textContent.includes("⚑"), 4000, "Row shows flag after Insert");
        await T.expectIpc("set_message_state", () => T.key("Insert"), (a) => a.flag === 0 && a.msgNids?.includes(nid));
        await waitFor(() => !rowOf()?.textContent.includes("⚑"), 4000, "Flag cleared by second Insert");

        const subjects = T.rowSubjects();
        T.key("End");
        await waitFor(() => subjects[subjects.length - 1].includes(T.text("hdr-subject").trim()), 4000,
          () => `End selects last row (pane: ${T.text("hdr-subject")}, last: ${subjects[subjects.length - 1]})`);
        T.key("Home");
        await waitFor(() => subjects[0].includes(T.text("hdr-subject").trim()), 4000,
          () => `Home selects first row (pane: ${T.text("hdr-subject")}, first: ${subjects[0]})`);
      },
    ],
    [
      "Arrow keys scroll the list only when the selected row would leave view (newest mail stays on top)",
      async () => {
        const list = $("message-list");
        const rows = T.rows();
        assert(rows.length >= 3, "Need 3 rows");
        const subjects = T.rowSubjects();
        const shows = (i) => () => subjects[i].includes(T.text("hdr-subject").trim());
        // Make the list just tall enough for the first two rows so it has to scroll for the third.
        const saved = list.getAttribute("style") || "";
        const h = rows[1].getBoundingClientRect().bottom - list.getBoundingClientRect().top + 4;
        list.style.flex = "none";
        list.style.height = `${h}px`;
        try {
          list.scrollTop = 0;
          T.key("Home");
          await waitFor(shows(0), 3000, "First row selected");
          T.key("ArrowDown");
          await waitFor(shows(1), 3000, "Second row selected");
          assert(list.scrollTop === 0, `Second row was already visible, list scrolled to ${list.scrollTop}`);
          T.key("ArrowDown");
          await waitFor(shows(2), 3000, "Third row selected");
          const lb = list.getBoundingClientRect(), rb = rows[2].getBoundingClientRect();
          assert(list.scrollTop > 0 && rb.bottom <= lb.bottom + 1 && rb.top > lb.top + 4,
            `Third row should sit at the bottom, not the top (scrollTop ${list.scrollTop}, row ${rb.top}-${rb.bottom}, list ${lb.top}-${lb.bottom})`);
        } finally {
          list.setAttribute("style", saved);
          list.scrollTop = 0;
        }
      },
    ],
    [
      "Reading-pane zoom: Ctrl+= in, Ctrl+- out, Ctrl+0 reset",
      async () => {
        await selectRow("Q4 Budget Proposal");
        const start = parseInt(T.text("reader-zoom-pct"), 10) || 100;
        T.key("=", ctrl);
        await waitFor(() => T.text("reader-zoom-pct") === `${start + 10}%`, 2000, () => `Zoom in (got ${T.text("reader-zoom-pct")})`);
        T.key("-", ctrl);
        T.key("-", ctrl);
        await waitFor(() => T.text("reader-zoom-pct") === `${start - 10}%`, 2000, () => `Zoom out twice (got ${T.text("reader-zoom-pct")})`);
        T.key("0", ctrl);
        await waitFor(() => T.text("reader-zoom-pct") === "100%", 2000, () => `Zoom reset (got ${T.text("reader-zoom-pct")})`);
      },
    ],
    [
      "Folders: Ctrl+Shift+E new folder, Ctrl+Y go to folder, F2 rename it, Ctrl+Shift+I back to Inbox",
      async () => {
        window.__OO_MOCK_PROMPT("Shortcut Folder");
        const cf = await T.expectIpc("create_folder", () => T.key("E", ctrlShift), (a) => a.name === "Shortcut Folder");
        assert(cf.args.storeId === MS, `Folder created in wrong store: ${cf.args.storeId}`);
        await waitFor(() => T.folderRow(MS, "Shortcut Folder"), 4000, "New folder in tree");
        const newNid = Number(T.folderRow(MS, "Shortcut Folder").dataset.folderNid || 0);

        window.__OO_MOCK_PROMPT("shortcut fol");
        const go = await T.expectIpc("get_arranged_messages", () => T.key("y", ctrl), (a) => a.storeId === MS && a.folderNid !== 101);
        if (newNid) assert(go.args.folderNid === newNid, `Ctrl+Y opened folder ${go.args.folderNid}, expected ${newNid}`);
        await waitFor(() => T.rows().length === 0, 4000, "Empty new folder shown");

        window.__OO_MOCK_PROMPT("Shortcut Renamed");
        const rn = await T.expectIpc("rename_folder", () => T.key("F2"), (a) => a.newName === "Shortcut Renamed");
        assert(rn.args.folderNid === go.args.folderNid, `F2 renamed ${rn.args.folderNid}, not the open folder ${go.args.folderNid}`);
        await waitFor(() => T.folderRow(MS, "Shortcut Renamed"), 4000, "Renamed folder in tree");

        window.__OO_MOCK_PROMPT("No Such Folder Anywhere");
        await T.expectNoIpc("get_arranged_messages", () => T.key("y", ctrl));

        await T.expectIpc("get_arranged_messages", () => T.key("I", ctrlShift), (a) => a.storeId === MS && a.folderNid === 101);
        await waitFor(() => T.rows().length === 3, 4000, "Back in Inbox (3 rows)");
      },
    ],
    [
      "Copy: Ctrl+Shift+Y opens Copy to Folder; Ctrl+Shift+V opens Move; Esc closes",
      async () => {
        await selectRow("Weekly Design Review");
        T.key("Y", ctrlShift);
        await waitFor(() => T.visible("move-copy-modal"), 3000, "Copy dialog via Ctrl+Shift+Y");
        assert(/copy/i.test(T.text("move-copy-modal")), `Dialog is not in Copy mode: ${T.text("move-copy-modal").slice(0, 120)}`);
        T.key("Escape");
        await waitFor(() => T.hidden("move-copy-modal"), 3000, "Esc closes Copy dialog");
        T.key("V", ctrlShift);
        await waitFor(() => T.visible("move-copy-modal"), 3000, "Move dialog via Ctrl+Shift+V");
        T.key("Escape");
        await waitFor(() => T.hidden("move-copy-modal"), 3000, "Esc closes Move dialog");
      },
    ],
    [
      "Triage: Backspace archives, Ctrl+Alt+J junks, Ctrl+Alt+Shift+J un-junks, Ctrl+D deletes",
      async () => {
        let nid = await selectRow("Weekly Design Review");
        const arc = await T.expectIpc("move_messages", () => T.key("Backspace"), (a) => a.msgNids?.includes(nid));
        assert(arc.args.destFolderNid === 106, `Backspace moved to folder ${arc.args.destFolderNid}, expected Archive (106)`);
        await waitFor(() => !hasRow("Weekly Design Review"), 4000, "Archived row gone");

        nid = await selectRow("Rust 1.90");
        await T.expectIpc("junk_action_message", () => T.key("j", { ctrlKey: true, altKey: true }),
          (a) => a.action === "block_sender" && a.msgNids?.includes(nid));
        await waitFor(() => !hasRow("Rust 1.90"), 4000, "Junked row gone from Inbox");

        T.folderRow(MS, "Junk Email").click();
        await waitFor(() => hasRow("Rust 1.90"), 4000, "Junked message is in Junk Email");
        await selectRow("Rust 1.90");
        window.__OO_MOCK_CONFIRM(false); // "also add to Safe Senders?" -> no
        const nj = await T.expectIpc("junk_action_message", () => T.key("J", { ctrlKey: true, altKey: true, shiftKey: true }),
          (a) => a.action === "not_junk");
        // A plain click selects only the clicked row: the Junk Cleaner's flagged
        // spam must not ride along with a key or ribbon action.
        assert(JSON.stringify(nj.args.msgNids) === JSON.stringify([nid]),
          `Not Junk hit ${JSON.stringify(nj.args.msgNids)}, expected only [${nid}]`);
        await waitFor(() => !hasRow("Rust 1.90"), 4000, "Not-junk row left Junk Email");
        assert(T.rows().length === 2, `Flagged spam must stay in Junk Email (rows: ${T.rowSubjects().join(" | ")})`);
        assert(T.visible("spam-infobar"), "Junk Cleaner bar should still show the flagged spam");
        assert(!document.querySelector(".msg-row.checked-row"), "No row should stay ticked after a plain click");
        assert(document.querySelectorAll(".msg-row.spam-hit").length === 2, "Flagged spam should stay highlighted");

        T.key("I", ctrlShift);
        await waitFor(() => hasRow("Rust 1.90") && hasRow("Q4 Budget"), 4000, "Inbox has Q4 Budget + Rust 1.90");
        nid = await selectRow("Rust 1.90");
        const del = await T.expectIpc("delete_messages", () => T.key("d", ctrl), (a) => a.msgNids?.includes(nid));
        assert(!del.args.permanent, "Ctrl+D must move to Deleted Items, not purge");
        await waitFor(() => !hasRow("Rust 1.90"), 4000, "Ctrl+D row gone");
      },
    ],
    [
      "Shift+Delete asks first: Cancel keeps the message, OK purges it (not in Deleted Items)",
      async () => {
        const nid = await selectRow("Q4 Budget Proposal");
        window.__OO_MOCK_CONFIRM(false);
        await T.expectNoIpc("delete_messages", () => T.key("Delete", { shiftKey: true }), 500);
        assert(hasRow("Q4 Budget Proposal"), "Cancelled Shift+Delete removed the row");

        window.__OO_MOCK_CONFIRM(true);
        const del = await T.expectIpc("delete_messages", () => T.key("Delete", { shiftKey: true }), (a) => a.msgNids?.includes(nid));
        assert(del.args.permanent === true, "Shift+Delete must be a permanent delete");
        await waitFor(() => !hasRow("Q4 Budget Proposal"), 4000, () => `Purged row gone (rows: ${T.rowSubjects().join(" | ")})`);
        T.folderRow(MS, "Deleted Items").click();
        await waitFor(() => hasRow("Rust 1.90"), 4000, "Deleted Items shows the Ctrl+D message");
        assert(!hasRow("Q4 Budget Proposal"), "Purged message must not be in Deleted Items");
        T.folderRow(MS, "Inbox").click();
        await waitFor(() => !hasRow("Rust 1.90") && !hasRow("Q4 Budget"), 4000, () => `Back in Inbox (rows: ${T.rowSubjects().join(" | ")})`);
      },
    ],
    [
      "Send/Receive: Shift+F9 syncs only the active account; Ctrl+M and F9 sync all",
      async () => {
        const waitIdle = () => waitFor(() => !T.text("status-sync").includes("Syncing"), 5000, () => `Sync idle (${T.text("status-sync")})`);
        let before = T.count("sync_account");
        T.key("F9", { shiftKey: true });
        await waitFor(() => T.count("sync_account") > before, 4000, "Shift+F9 synced");
        await waitIdle();
        await new Promise((r) => setTimeout(r, 300));
        const one = T.calls("sync_account").slice(before).map((c) => c.args.accountId);
        assert(JSON.stringify(one) === JSON.stringify(["acct-ms-1"]), `Shift+F9 synced ${JSON.stringify(one)}`);

        for (const [k, o, label] of [["m", ctrl, "Ctrl+M"], ["F9", {}, "F9"]]) {
          before = T.count("sync_account");
          T.key(k, o);
          await waitFor(() => T.count("sync_account") >= before + 2, 5000, `${label} synced both accounts`);
          await waitIdle();
        }
      },
    ],
    [
      "Modules: Ctrl+2/3/1 switch views; Ctrl+Shift+A/Q/C create from anywhere; Ctrl+Shift+B opens People",
      async () => {
        T.key("2", ctrl);
        await waitFor(() => T.visible("view-calendar"), 4000, "Calendar (Ctrl+2)");
        T.key("3", ctrl);
        await waitFor(() => T.visible("view-people"), 4000, "People (Ctrl+3)");
        await inMail();

        T.key("A", ctrlShift);
        await waitFor(() => T.visible("view-calendar") && T.visible("cal-editor-modal"), 4000, "New Appointment (Ctrl+Shift+A)");
        T.key("Escape");
        await waitFor(() => T.hidden("cal-editor-modal"), 3000, "Esc closes appointment");
        await inMail();

        T.key("Q", ctrlShift);
        await waitFor(() => T.visible("cal-editor-modal"), 4000, "New Meeting (Ctrl+Shift+Q)");
        T.key("Escape");
        await waitFor(() => T.hidden("cal-editor-modal"), 3000, "Esc closes meeting");
        await inMail();

        T.key("C", ctrlShift);
        await waitFor(() => T.visible("view-people") && $("ppl-ed-display")?.checkVisibility(), 4000, "New Contact (Ctrl+Shift+C)");
        T.key("Escape");
        await waitFor(() => !$("ppl-ed-display")?.checkVisibility(), 3000, "Esc closes contact editor");

        // Message keys must not act on the hidden mail selection while in People.
        await T.expectNoIpc("delete_messages", () => T.key("Delete"));
        await T.expectNoIpc("open_compose_window", () => T.key("r", ctrl));

        await inMail();
        T.key("B", ctrlShift);
        await waitFor(() => T.visible("view-people"), 4000, "Address Book (Ctrl+Shift+B)");
        await inMail();
      },
    ],
  ]);
});
