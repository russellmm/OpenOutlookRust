// Automated E2E Test Suite for reminders.html (Reminders Popout WASM)
window.addEventListener("load", () => {
  const waitFor = window.__OO_WAIT_FOR;
  const assert = window.__OO_ASSERT;
  const lastIpc = (cmd) => [...window.__OO_IPC_LOG].reverse().find((x) => x.cmd === cmd);

  window.__OO_RUN_SUITE("reminders.html (Rust-WASM Reminders Popout)", [
    [
      "Renders 2 due reminders, Snooze calls snooze_reminders, Dismiss calls dismiss_reminders",
      async () => {
        await waitFor(
          () => document.querySelectorAll(".rem-row").length === 2,
          8000,
          "2 reminder rows"
        );
        const text = document.body.textContent || "";
        assert(text.includes("Quarterly Review") && text.includes("Call Dentist"), "Missing dummy reminders");

        // Snooze first reminder
        const snoozeBtn = Array.from(document.querySelectorAll("button")).find((b) => b.textContent.trim() === "Snooze");
        assert(snoozeBtn && !snoozeBtn.disabled, "Snooze button missing or disabled");
        snoozeBtn.click();
        await waitFor(() => lastIpc("snooze_reminders"), 4000, "snooze_reminders IPC");

        // Dismiss remaining reminder
        await waitFor(() => document.querySelectorAll(".rem-row").length === 1, 4000, "1 reminder left");
        const dismissBtn = Array.from(document.querySelectorAll("button")).find((b) => b.textContent.trim() === "Dismiss");
        assert(dismissBtn && !dismissBtn.disabled, "Dismiss button missing or disabled");
        dismissBtn.click();
        await waitFor(() => lastIpc("dismiss_reminders"), 4000, "dismiss_reminders IPC");
      },
    ],
  ]);
});
