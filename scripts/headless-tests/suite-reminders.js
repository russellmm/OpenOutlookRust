// Automated E2E Test Suite for reminders.html (Reminders Popout WASM)
window.addEventListener("load", () => {
  const waitFor = window.__OO_WAIT_FOR;
  const assert = window.__OO_ASSERT;
  const T = window.__OO_T;
  const btn = (label) => Array.from(document.querySelectorAll("button")).find((b) => b.textContent.trim() === label);
  const subjects = () => T.rows(".rem-row").map((r) => r.textContent);

  window.__OO_RUN_SUITE("reminders.html (Rust-WASM Reminders Popout)", [
    [
      "Shows 2 due reminders; Open Item focuses the event date in Calendar",
      async () => {
        await waitFor(() => T.rows(".rem-row").length === 2, 8000, "2 reminder rows");
        const s = subjects().join(" | ");
        assert(s.includes("Quarterly Review") && s.includes("Call Dentist"), `Missing reminders: ${s}`);
        const open = btn("Open Item");
        assert(open && !open.disabled, "Open Item button missing or disabled");
        const f = await T.expectIpc("focus_calendar_date", () => open.click());
        assert(JSON.stringify(f.args).includes("2026-12-09"), `Open Item focused wrong date: ${JSON.stringify(f.args)}`);
      },
    ],
    [
      "Snooze removes the selected reminder; Dismiss clears the last one and shows the empty state",
      async () => {
        const firstSubject = subjects()[0].includes("Quarterly Review") ? "Quarterly Review" : "Call Dentist";
        const sn = await T.expectIpc("snooze_reminders", () => btn("Snooze").click());
        assert((sn.args.targets || []).length === 1, `Snooze should target 1 reminder, got ${JSON.stringify(sn.args.targets)}`);
        await waitFor(() => T.rows(".rem-row").length === 1, 4000, "1 reminder left after Snooze");
        assert(!subjects().join(" ").includes(firstSubject), `Snoozed reminder "${firstSubject}" still listed`);

        const dismiss = btn("Dismiss");
        assert(dismiss && !dismiss.disabled, "Dismiss button missing or disabled");
        await T.expectIpc("dismiss_reminders", () => dismiss.click());
        await waitFor(() => T.rows(".rem-row").length === 0, 4000, "No reminders left after Dismiss");
        // The window does not auto-close when empty (verified in reminders.rs); it shows an empty state instead.
        await waitFor(() => document.body.textContent.includes("No active reminders"), 3000, "Empty-state text shown");
        await waitFor(() => !btn("Dismiss") || btn("Dismiss").disabled, 2000, "Dismiss disabled with nothing selected");
      },
    ],
  ]);
});
