// Automated E2E Test Suite for reader.html (Popout Message Reader WASM)
window.addEventListener("load", () => {
  const waitFor = window.__OO_WAIT_FOR;
  const assert = window.__OO_ASSERT;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

  window.__OO_RUN_SUITE("reader.html (Rust-WASM Popout Reader)", [
    [
      "Loads dummy message, renders subject, sender, attachment chip, and toggles Plain Text",
      async () => {
        await waitFor(
          () => (document.getElementById("r-subject")?.textContent || "").includes("Q4 Budget Proposal"),
          8000,
          "Reader subject"
        );
        const fromText = document.getElementById("r-from")?.textContent || "";
        assert(fromText.includes("Carol Designer"), `Unexpected reader From: ${fromText}`);
        const attText = document.getElementById("r-attachments")?.textContent || "";
        assert(attText.includes("budget.xlsx"), `Missing attachment chip: ${attText}`);

        const btnPlain = document.getElementById("r-plaintext");
        assert(btnPlain, "Plain Text button missing");
        btnPlain.click();
        await sleep(60);
        assert(btnPlain.classList.contains("active-toggle"), "Plain Text toggle did not activate");
        const plainEl = document.getElementById("r-plain");
        assert(plainEl && !plainEl.classList.contains("hidden"), "Plain text pane did not show");
        assert(
          (plainEl.textContent || "").includes("attached Q4 budget spreadsheet"),
          `Unexpected plain text content: ${plainEl.textContent}`
        );
      },
    ],
  ]);
});
