// Automated E2E Test Suite for compose.html (Rust-WASM Compose + Partial-Word Font Resize regression)
window.addEventListener("load", () => {
  const waitFor = window.__OO_WAIT_FOR;
  const assert = window.__OO_ASSERT;
  const T = window.__OO_T;
  const $ = T.$;

  const selectEditorRange = (start, end) => {
    const textNode = $("editor").firstChild.firstChild;
    const range = document.createRange();
    range.setStart(textNode, start);
    range.setEnd(textNode, end);
    const sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
    document.dispatchEvent(new Event("selectionchange"));
  };

  window.__OO_RUN_SUITE("compose.html (Rust-WASM Compose + Partial Font Resize)", [
    [
      "Compose boots with both From accounts, ribbon tabs switch, To autocomplete accepts a suggestion",
      async () => {
        await waitFor(() => ($("f-account")?.options?.length || 0) >= 2, 8000, "From account dropdown populated");
        document.querySelector('[data-compose-tab="insert"]').click();
        await waitFor(() => T.visible("cr-insert"), 2000, "Insert ribbon open");
        document.querySelector('[data-compose-tab="message"]').click();
        await waitFor(() => T.hidden("cr-insert"), 2000, "Insert ribbon closed after switching back");

        T.setInput("f-to", "car");
        await waitFor(() => T.visible("recip-suggest-popup"), 4000, "Recipient autocomplete popup");
        const row = document.querySelector("#recip-suggest-popup .recip-suggest-row");
        assert(row && row.textContent.includes("carol@example.org"), `Unexpected suggestion: ${row?.textContent}`);
        row.click();
        await waitFor(() => $("f-to").value.includes("carol@example.org"), 4000, "Autocomplete accepted into To");
        await waitFor(() => T.hidden("recip-suggest-popup"), 2000, "Popup closed after accept");
      },
    ],
    [
      "Regression: partial-word selection stays highlighted across repeated font grow/shrink",
      async () => {
        $("editor").focus();
        $("editor").innerHTML = "<div>test forward</div>";
        selectEditorRange(0, 7); // "test fo"
        const growBtn = document.querySelector('[data-font-step="1"]');
        const shrinkBtn = document.querySelector('[data-font-step="-1"]');
        for (const [btn, label] of [[growBtn, "1st grow"], [growBtn, "2nd grow"], [shrinkBtn, "shrink"]]) {
          btn.click();
          await waitFor(() => window.getSelection().toString() === "test fo", 1000, () => `After ${label}, selection is "${window.getSelection().toString()}"`);
        }
      },
    ],
    [
      "Keyboard: Ctrl+Shift+> / < grow and shrink font; Ctrl+Shift+B opens Select Names, Esc closes it",
      async () => {
        $("editor").focus();
        $("editor").innerHTML = "<div>shortcut sizing</div>";
        selectEditorRange(0, 8);
        const size = () => Number($("fmt-size").value);
        const start = size();
        T.key(">", { ctrlKey: true, shiftKey: true });
        await waitFor(() => size() > start, 2000, () => `Ctrl+Shift+> grew font (still ${size()}pt)`);
        const grown = size();
        T.key("<", { ctrlKey: true, shiftKey: true });
        await waitFor(() => size() < grown, 2000, () => `Ctrl+Shift+< shrank font (still ${size()}pt)`);
        assert(size() === start, `Grow then shrink should return to ${start}pt, got ${size()}pt`);

        T.key("B", { ctrlKey: true, shiftKey: true });
        await waitFor(() => T.visible("select-names-modal"), 3000, "Select Names via Ctrl+Shift+B");
        T.key("Escape");
        await waitFor(() => T.hidden("select-names-modal"), 2000, "Esc closes Select Names");
      },
    ],
    [
      "Select Names: pick Carol -> To -> OK fills the To field; Cancel leaves it unchanged",
      async () => {
        T.setInput("f-to", "");
        $("btn-pick-to").click();
        await waitFor(() => T.visible("select-names-modal"), 4000, "Select Names modal open");
        await waitFor(() => document.querySelectorAll("#sn-list .sn-row").length >= 2, 4000, "Select Names contacts");
        const carol = Array.from(document.querySelectorAll("#sn-list .sn-row")).find((r) => r.textContent.includes("carol@example.org"));
        assert(carol, "Carol missing from Select Names");
        carol.click();
        document.querySelector('.sn-add-btn[data-sn-target="to"]').click();
        await waitFor(() => ($("sn-to").value || "").includes("carol@example.org"), 3000, "Carol added to Select Names To box");
        $("btn-sn-ok").click();
        await waitFor(() => T.hidden("select-names-modal"), 2000, "Select Names closed by OK");
        assert($("f-to").value.includes("carol@example.org"), `To field not filled from Select Names: "${$("f-to").value}"`);

        const toBefore = $("f-to").value;
        $("btn-pick-to").click();
        await waitFor(() => T.visible("select-names-modal"), 4000, "Select Names reopened");
        $("btn-sn-cancel").click();
        await waitFor(() => T.hidden("select-names-modal"), 2000, "Select Names closed by Cancel");
        assert($("f-to").value === toBefore, "Cancel changed the To field");
      },
    ],
    [
      "Save Draft button and Ctrl+S save the draft; Alt+S sends the message and closes the window",
      async () => {
        T.setInput("f-subject", "Headless Compose Test");
        await T.expectIpc("save_compose_draft", () => $("btn-save-draft").click());
        const draft = await T.expectIpc("save_compose_draft", () => T.key("s", { ctrlKey: true }));
        assert(JSON.stringify(draft.args).includes("Headless Compose Test"), `Draft missing subject: ${JSON.stringify(draft.args)}`);
        assert(JSON.stringify(draft.args).includes("carol@example.org"), "Draft missing To recipient");

        const sent = await T.expectIpc("send_compose_message", () => T.key("s", { altKey: true }));
        assert(JSON.stringify(sent.args).includes("Headless Compose Test"), `Send missing subject: ${JSON.stringify(sent.args)}`);
        assert(JSON.stringify(sent.args).includes("carol@example.org"), `Send missing To recipient: ${JSON.stringify(sent.args).slice(0, 600)}`);
        await waitFor(() => T.count("close_compose_window") > 0, 4000, "Compose window closed after successful send");
      },
    ],
  ]);
});
