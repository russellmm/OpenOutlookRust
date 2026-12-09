// Automated E2E Test Suite for compose.html in Forward mode (prefill, attachment & remote image preservation)
window.addEventListener("load", () => {
  const waitFor = window.__OO_WAIT_FOR;
  const assert = window.__OO_ASSERT;
  const T = window.__OO_T;
  const $ = T.$;

  window.__OO_RUN_SUITE("compose.html (Forward Mode — Attachment & Remote Image Preservation)", [
    [
      "Prefills Fwd: subject + quoted body, keeps budget.xlsx & remote image proxy, sends them, closes window",
      async () => {
        await waitFor(() => ($("f-subject")?.value || "").includes("Fwd: Q4 Budget Proposal"), 8000, "Forwarded subject prefilled");
        assert(($("f-to").value || "") === "", "Forward must start with an empty To field");
        await waitFor(() => T.text("compose-att-list").includes("budget.xlsx"), 4000, "budget.xlsx preserved attachment chip");
        const edHtml = $("editor")?.innerHTML || "";
        assert(edHtml.includes('data-oo-remote-src="https://cdn.example.org/banner.png"'), `Expected proxied remote image in editor, got: ${edHtml}`);
        assert(edHtml.includes("Carol Designer"), "Forwarded header (From: Carol Designer) missing from quoted body");

        T.setInput("f-to", "alice.tester@outlook.com");
        const sent = await T.expectIpc("send_compose_message", () => $("btn-send").click(), () => true, 5000);
        const a = JSON.stringify(sent.args);
        assert(a.includes("Fwd: Q4 Budget Proposal"), "Forwarded subject mismatch on send");
        assert(a.includes("alice.tester@outlook.com"), "Forward sent without the typed recipient");
        assert(a.includes("budget.xlsx"), "Forward sent without the original attachment");
        assert(a.includes("cdn.example.org/banner.png"), "Forward sent without the original remote image URL");
        await waitFor(() => T.count("close_compose_window") > 0, 4000, "Compose window closed after send");
      },
    ],
  ]);
});
