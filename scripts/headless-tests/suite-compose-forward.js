// Automated E2E Test Suite for compose.html in Forward mode (prefill, attachment & remote image preservation)
window.addEventListener("load", () => {
  const waitFor = window.__OO_WAIT_FOR;
  const assert = window.__OO_ASSERT;
  const lastIpc = (cmd) => [...window.__OO_IPC_LOG].reverse().find((x) => x.cmd === cmd);

  window.__OO_RUN_SUITE("compose.html (Forward Mode — Attachment & Remote Image Preservation)", [
    [
      "Prefills Fwd: subject, preserves budget.xlsx attachment & remote image proxy, and sends",
      async () => {
        await waitFor(
          () => (document.getElementById("f-subject")?.value || "").includes("Fwd: Q4 Budget Proposal"),
          8000,
          "Forwarded subject prefilled"
        );
        await waitFor(
          () => (document.getElementById("compose-att-list")?.textContent || "").includes("budget.xlsx"),
          4000,
          "budget.xlsx preserved attachment chip"
        );
        const edHtml = document.getElementById("editor")?.innerHTML || "";
        assert(
          edHtml.includes("data-oo-remote-src=\"https://cdn.example.org/banner.png\""),
          `Expected proxied remote image data-oo-remote-src in forward editor, got: ${edHtml}`
        );

        const toInp = document.getElementById("f-to");
        toInp.value = "alice.tester@outlook.com";
        toInp.dispatchEvent(new Event("input", { bubbles: true }));
        document.getElementById("btn-send").click();
        const sent = await waitFor(() => lastIpc("send_compose_message"), 5000, "send_compose_message IPC");
        assert(sent.args.subject.includes("Fwd: Q4 Budget Proposal"), "Forwarded subject mismatch on send");
      },
    ],
  ]);
});
