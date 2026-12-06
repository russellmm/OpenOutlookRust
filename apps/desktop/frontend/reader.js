const { invoke } = window.__TAURI__.core;
const dialog = window.__TAURI__.dialog;

if (localStorage.getItem("oo.theme") === "dark") {
  document.documentElement.setAttribute("data-theme", "dark");
}

const params = new URLSearchParams(window.location.search);
const storeId = params.get("store") || null;
const msgNid = Number(params.get("nid"));

const elSubject = document.getElementById("r-subject");
const elAvatar = document.getElementById("r-avatar");
const elFrom = document.getElementById("r-from");
const elTo = document.getElementById("r-to");
const elDate = document.getElementById("r-date");
const elAtts = document.getElementById("r-attachments");
const elTrustBanner = document.getElementById("r-trust-banner");
const elTrustText = document.getElementById("r-trust-text");
const elFrame = document.getElementById("r-frame");
wireEmailFrameLinks(elFrame, () => storeId);
const elPlain = document.getElementById("r-plain");
const elStatus = document.getElementById("r-status");
const elPopup = document.getElementById("popup-menu");

let renderedMsg = null;
let showPlain = false;

function formatBytes(n) {
  if (!n || n <= 0) return "";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

function initialsFrom(name, email) {
  const raw = (name || email || "?").replace(/["<>]/g, "").trim();
  const parts = raw.split(/\s+/).filter(Boolean);
  if (parts.length >= 2) return (parts[0][0] + parts[parts.length - 1][0]).toUpperCase();
  return raw.slice(0, 2).toUpperCase() || "?";
}

function closePopup() {
  elPopup.classList.add("hidden");
  elPopup.innerHTML = "";
}

function showPopup(anchor, items) {
  elPopup.innerHTML = "";
  for (const item of items) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "popup-menu-item";
    btn.textContent = item.label;
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      closePopup();
      item.onClick();
    });
    elPopup.appendChild(btn);
  }
  elPopup.classList.remove("hidden");
  const rect = anchor.getBoundingClientRect();
  elPopup.style.left = `${Math.min(window.innerWidth - 200, Math.max(6, rect.left))}px`;
  elPopup.style.top = `${Math.min(window.innerHeight - 120, rect.bottom + 4)}px`;
}

document.addEventListener("click", (e) => {
  if (!elPopup.classList.contains("hidden") && !elPopup.contains(e.target)) closePopup();
});

async function loadMessage(loadExternal) {
  if (!Number.isFinite(msgNid)) {
    elStatus.textContent = "Invalid message ID.";
    return;
  }
  try {
    const msg = await invoke("read_message", { storeId, msgNid, loadExternal });
    renderedMsg = msg;
    document.title = `${msg.subject || "Message"} — OpenOutlook`;
    elSubject.textContent = msg.subject || "(No subject)";
    elAvatar.textContent = initialsFrom(msg.sender_name, msg.sender_email);
    elFrom.textContent =
      msg.sender_name && msg.sender_email && msg.sender_name !== msg.sender_email
        ? `${msg.sender_name} <${msg.sender_email}>`
        : msg.sender_name || msg.sender_email || "(Unknown)";
    elTo.textContent = msg.to || "(Undisclosed recipients)";
    elDate.textContent = msg.received_iso || msg.sent_iso || "";

    const visibleAtts = (msg.attachments || []).filter((a) => !a.hidden);
    if (visibleAtts.length > 0) {
      elAtts.innerHTML = "";
      for (const att of visibleAtts) {
        const chip = document.createElement("button");
        chip.type = "button";
        chip.className = "att-chip";
        chip.style.cursor = "pointer";
        chip.textContent = `📎 ${att.filename} (${formatBytes(att.size)})`;
        chip.addEventListener("click", (e) => {
          e.stopPropagation();
          showPopup(chip, [
            {
              label: "Save As…",
              onClick: async () => {
                const dest = await dialog.save({ defaultPath: att.filename, title: "Save Attachment" });
                if (!dest) return;
                const res = await invoke("save_attachment", {
                  storeId,
                  msgNid,
                  attIndex: att.index,
                  destPath: String(dest),
                });
                elStatus.textContent = res;
              },
            },
            {
              label: "Open",
              onClick: async () => {
                try {
                  const res = await invoke("open_attachment", {
                    storeId,
                    msgNid,
                    attIndex: att.index,
                  });
                  elStatus.textContent = res;
                } catch (err) {
                  elStatus.textContent = String(err);
                }
              },
            },
          ]);
        });
        elAtts.appendChild(chip);
      }
      elAtts.classList.remove("hidden");
    } else {
      elAtts.classList.add("hidden");
    }

    const phish = document.getElementById("r-phish-bar");
    document.getElementById("r-phish-text").textContent = msg.stats?.phishing_warning || "";
    phish.classList.toggle("hidden", !msg.stats?.phishing_warning);

    const blocked = msg.stats?.remote_images_blocked || 0;
    if (blocked > 0 && !msg.remote_loaded) {
      elTrustText.textContent = `To help protect your privacy, ${blocked} external image(s) were blocked.`;
      elTrustBanner.classList.remove("hidden");
    } else {
      elTrustBanner.classList.add("hidden");
    }

    renderBody();
    elStatus.textContent = "Ready";
  } catch (e) {
    elStatus.textContent = `Failed loading message: ${e}`;
  }
}

function renderBody() {
  if (!renderedMsg) return;
  document.getElementById("r-plaintext").classList.toggle("active-toggle", showPlain);
  if (showPlain) {
    elFrame.classList.add("hidden");
    elPlain.textContent = renderedMsg.plain_text || "(No plain-text content)";
    elPlain.classList.remove("hidden");
  } else {
    elPlain.classList.add("hidden");
    elFrame.srcdoc = renderedMsg.safe_html;
    elFrame.classList.remove("hidden");
  }
}

document.getElementById("r-reply").addEventListener("click", () => {
  invoke("open_compose_window", { storeId, draftNid: null, mode: "reply", sourceNid: msgNid });
});
document.getElementById("r-reply-all").addEventListener("click", () => {
  invoke("open_compose_window", { storeId, draftNid: null, mode: "reply_all", sourceNid: msgNid });
});
document.getElementById("r-forward").addEventListener("click", () => {
  invoke("open_compose_window", { storeId, draftNid: null, mode: "forward", sourceNid: msgNid });
});
document.getElementById("r-delete").addEventListener("click", async () => {
  try {
    await invoke("delete_messages", { storeId, msgNids: [msgNid], permanent: false });
    invoke("close_compose_window").catch(() => window.close());
  } catch (e) {
    elStatus.textContent = `Delete failed: ${e}`;
  }
});
document.getElementById("r-export-eml").addEventListener("click", async () => {
  try {
    const safeSubj = (renderedMsg?.subject || "message").replace(/[^a-zA-Z0-9._-]+/g, "_").slice(0, 60);
    const dest = await dialog.save({
      defaultPath: `${safeSubj}.eml`,
      title: "Export Message as EML",
      filters: [{ name: "Email Message", extensions: ["eml"] }],
    });
    if (!dest) return;
    const res = await invoke("export_message_eml", { storeId, msgNid, destPath: String(dest) });
    elStatus.textContent = res;
  } catch (e) {
    elStatus.textContent = `Export failed: ${e}`;
  }
});
document.getElementById("r-plaintext").addEventListener("click", () => {
  showPlain = !showPlain;
  renderBody();
});
document.getElementById("r-load-ext").addEventListener("click", () => loadMessage(true));
document.getElementById("r-close").addEventListener("click", () => {
  invoke("close_compose_window").catch(() => window.close());
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") invoke("close_compose_window").catch(() => window.close());
});

loadMessage(false);
