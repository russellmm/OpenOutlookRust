// Automated E2E Test Suite for compose.html (Phase 4.3 Rust-WASM + Partial-Word Font Resize Fix)
window.addEventListener("load", () => {
  const waitFor = window.__OO_WAIT_FOR;
  const assert = window.__OO_ASSERT;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const lastIpc = (cmd) => [...window.__OO_IPC_LOG].reverse().find((x) => x.cmd === cmd);

  window.__OO_RUN_SUITE("compose.html (Rust-WASM Compose + Partial Font Resize)", [
    [
      "Compose boots with dummy accounts, 4 ribbon tabs, and autocomplete",
      async () => {
        await waitFor(
          () => (document.getElementById("f-account")?.options?.length || 0) >= 2,
          8000,
          "From account dropdown populated"
        );
        // Switch ribbon tabs
        document.querySelector('[data-compose-tab="insert"]').click();
        await sleep(30);
        assert(!document.getElementById("cr-insert").classList.contains("hidden"), "Insert ribbon did not open");
        document.querySelector('[data-compose-tab="message"]').click();
        await sleep(30);

        // Autocomplete on To field
        const toInput = document.getElementById("f-to");
        toInput.focus();
        toInput.value = "car";
        toInput.dispatchEvent(new Event("input", { bubbles: true }));
        await waitFor(
          () => !document.getElementById("recip-suggest-popup").classList.contains("hidden"),
          4000,
          "Recipient autocomplete popup"
        );
        document.querySelector("#recip-suggest-popup .recip-suggest-row").click();
        await waitFor(() => toInput.value.includes("carol@example.org"), 4000, "Autocomplete accepted");
      },
    ],
    [
      "Regression: Partial-word selection stays highlighted on repeated font grow/shrink",
      async () => {
        const ed = document.getElementById("editor");
        ed.focus();
        ed.innerHTML = "<div>test forward</div>";
        const textNode = ed.firstChild.firstChild;
        const range = document.createRange();
        range.setStart(textNode, 0);
        range.setEnd(textNode, 7); // "test fo"
        const sel = window.getSelection();
        sel.removeAllRanges();
        sel.addRange(range);
        document.dispatchEvent(new Event("selectionchange"));
        await sleep(40);

        const growBtn = document.querySelector('[data-font-step="1"]');
        const shrinkBtn = document.querySelector('[data-font-step="-1"]');
        growBtn.click();
        await sleep(40);
        let selectedText = window.getSelection().toString();
        assert(selectedText === "test fo", `After 1st grow, expected selection "test fo", got "${selectedText}"`);

        growBtn.click();
        await sleep(40);
        selectedText = window.getSelection().toString();
        assert(selectedText === "test fo", `After 2nd grow, expected selection "test fo", got "${selectedText}"`);

        shrinkBtn.click();
        await sleep(40);
        selectedText = window.getSelection().toString();
        assert(selectedText === "test fo", `After shrink, expected selection "test fo", got "${selectedText}"`);
      },
    ],
    [
      "Select Names modal, Check Names, Save Draft & Send",
      async () => {
        document.getElementById("btn-pick-to").click();
        await waitFor(
          () => !document.getElementById("select-names-modal").classList.contains("hidden"),
          4000,
          "Select Names modal open"
        );
        await waitFor(() => document.querySelectorAll("#sn-list .sn-row").length >= 2, 4000, "Select Names contacts");
        document.getElementById("btn-sn-cancel").click();
        await sleep(40);

        document.getElementById("f-subject").value = "Headless Compose Test";
        document.getElementById("btn-save-draft").click();
        await waitFor(() => lastIpc("save_compose_draft"), 4000, "save_compose_draft IPC");

        document.getElementById("btn-send").click();
        await waitFor(() => lastIpc("send_compose_message"), 4000, "send_compose_message IPC");
      },
    ],
  ]);
});
