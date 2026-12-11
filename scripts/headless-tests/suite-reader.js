// Automated E2E Test Suite for reader.html (Popout Message Reader WASM)
window.addEventListener("load", () => {
  const waitFor = window.__OO_WAIT_FOR;
  const assert = window.__OO_ASSERT;
  const T = window.__OO_T;
  const $ = T.$;
  const isThisMsg = (a) => JSON.stringify(a).includes("1001");

  window.__OO_RUN_SUITE("reader.html (Rust-WASM Popout Reader)", [
    [
      "Loads message: subject, sender, attachment chip; Plain Text toggles on and off",
      async () => {
        await waitFor(() => T.text("r-subject").includes("Q4 Budget Proposal"), 8000, "Reader subject");
        assert(T.text("r-from").includes("Carol Designer"), `Unexpected reader From: ${T.text("r-from")}`);
        assert(T.text("r-attachments").includes("budget.xlsx"), `Missing attachment chip: ${T.text("r-attachments")}`);

        const btnPlain = $("r-plaintext");
        btnPlain.click();
        await waitFor(() => btnPlain.classList.contains("active-toggle") && T.visible("r-plain"), 2000, "Plain text on");
        assert(T.text("r-plain").includes("attached Q4 budget spreadsheet"), `Unexpected plain text: ${T.text("r-plain")}`);
        btnPlain.click();
        await waitFor(() => !btnPlain.classList.contains("active-toggle") && T.hidden("r-plain"), 2000, "Plain text off");

        await window.__OO_EMIT("ui-state-updated", { theme: "dark" });
        await waitFor(() => document.documentElement.getAttribute("data-theme") === "dark", 3000, "Popout syncs dark theme via ui-state-updated");
        await window.__OO_EMIT("ui-state-updated", { theme: "light" });
        await waitFor(() => !document.documentElement.getAttribute("data-theme"), 3000, "Popout syncs light theme via ui-state-updated");
      },
    ],
    [
      "Popout reader links: clicking a link (or text inside it) opens browser; mailto opens Compose",
      async () => {
        const frame = $("r-frame");
        const link = (id) => frame && frame.contentDocument && frame.contentDocument.getElementById(id);
        await waitFor(() => link("budget-link"), 4000, "Popout iframe links loaded");
        const ext = await T.expectIpc("open_external_url", () => link("budget-link").querySelector("span").click());
        assert(ext.args.url === "https://example.org/q4-budget", `Popout opened wrong URL: ${ext.args.url}`);
        const comp = await T.expectIpc("open_compose_window", () => link("budget-mailto").click());
        assert(comp.args.toEmail === "carol@example.org" || comp.args.to_email === "carol@example.org", `Popout mailto args: ${JSON.stringify(comp.args)}`);
      },
    ],
    [
      "Keyboard: Ctrl+R, Ctrl+Shift+R, Ctrl+F respond; F12 saves .eml; Ctrl+P prints",
      async () => {
        await T.expectIpc("open_compose_window", () => T.key("r", { ctrlKey: true }), (a) => a.mode === "reply" && isThisMsg(a));
        await T.expectIpc("open_compose_window", () => T.key("R", { ctrlKey: true, shiftKey: true }), (a) => a.mode === "reply_all" && isThisMsg(a));
        await T.expectIpc("open_compose_window", () => T.key("f", { ctrlKey: true }), (a) => a.mode === "forward" && isThisMsg(a));
        await T.expectIpc("export_message_eml", () => T.key("F12"), isThisMsg);
        await T.expectIpc("__window_print__", () => T.key("p", { ctrlKey: true }));
        assert(T.count("delete_messages") === 0 && T.count("close_compose_window") === 0, "Keys above must not delete or close");
      },
    ],
    [
      "Actions target this message: Download Pictures, Reply, Reply All, Forward, Export EML; Delete closes window",
      async () => {
        await T.expectIpc("read_message", () => $("r-load-ext").click(), (a) => a.loadExternal === true && isThisMsg(a));
        await T.expectIpc("open_compose_window", () => $("r-reply").click(), (a) => a.mode === "reply" && isThisMsg(a));
        await T.expectIpc("open_compose_window", () => $("r-reply-all").click(), (a) => a.mode === "reply_all" && isThisMsg(a));
        await T.expectIpc("open_compose_window", () => $("r-forward").click(), (a) => a.mode === "forward" && isThisMsg(a));
        await T.expectIpc("export_message_eml", () => $("r-export-eml").click(), isThisMsg);
        const del = await T.expectIpc("delete_messages", () => $("r-delete").click(), (a) => (a.msgNids || []).includes(1001));
        assert(del.args.storeId === "acct:acct-ms-1", `Deleted from wrong store: ${del.args.storeId}`);
        await waitFor(() => T.count("close_compose_window") > 0, 4000, "Reader window closed after Delete");
      },
    ],
  ]);
});
