const { invoke } = window.__TAURI__.core;

// Inherit Office Light / Dark theme from main window
if (localStorage.getItem("oo.theme") === "dark") {
  document.documentElement.setAttribute("data-theme", "dark");
}

const editor = document.getElementById("editor");
const plainEditor = document.getElementById("plain-editor");
const htmlPreview = document.getElementById("html-preview");
const statusLeft = document.getElementById("status-left");
const statusRight = document.getElementById("status-right");
const inputAccount = document.getElementById("f-account");
const inputTo = document.getElementById("f-to");
const inputCc = document.getElementById("f-cc");
const inputBcc = document.getElementById("f-bcc");
const rowBcc = document.getElementById("row-bcc");
const inputSubject = document.getElementById("f-subject");
const rowAttachments = document.getElementById("row-attachments");
const attListEl = document.getElementById("compose-att-list");
const impBadgeEl = document.getElementById("imp-badge");
const dropOverlay = document.getElementById("compose-drop-overlay");
const btnSend = document.getElementById("btn-send");
const btnSendLabel = btnSend.querySelector("span");

const suggestPopup = document.getElementById("recip-suggest-popup");
const snModal = document.getElementById("select-names-modal");
const snSearch = document.getElementById("sn-search");
const snBook = document.getElementById("sn-book");
const snList = document.getElementById("sn-list");
const snTo = document.getElementById("sn-to");
const snCc = document.getElementById("sn-cc");
const snBcc = document.getElementById("sn-bcc");
const snCount = document.getElementById("sn-count");
const cnModal = document.getElementById("check-names-modal");
const cnBody = document.getElementById("cn-body");
const itModal = document.getElementById("insert-table-modal");

// Compose state
let editingDraftNid = null;
let serverDraftId = null;
let composeStoreId = null;
let composeAppSettings = null;
let composeIsHtml = true;
let composeImportance = "normal"; // "low" | "normal" | "high"
let composeInReplyTo = null;
let composeReferences = null;
let composeAttachments = []; // ComposeAttachmentDto[]
let accountsList = [];
let recipientDir = { account_label: "Mailbox", contacts: [], recent: [], merged: [] };
let savedEditorRange = null;

function setStatus(msg) {
  statusLeft.textContent = msg;
}

function updateRightStatus() {
  const fmt = composeIsHtml ? "HTML Format" : "Plain Text";
  const attInfo =
    composeAttachments.length > 0
      ? ` · ${composeAttachments.length} attachment${composeAttachments.length === 1 ? "" : "s"} (${formatSize(
          composeAttachments.reduce((s, a) => s + (a.size_bytes || 0), 0)
        )})`
      : "";
  const impInfo =
    composeImportance === "high"
      ? " · High Importance"
      : composeImportance === "low"
        ? " · Low Importance"
        : "";
  statusRight.textContent = `${fmt}${attInfo}${impInfo}`;
}

function formatSize(bytes) {
  const b = Number(bytes) || 0;
  if (b < 1024) return `${b} B`;
  if (b < 1024 * 1024) return `${(b / 1024).toFixed(1)} KB`;
  return `${(b / (1024 * 1024)).toFixed(2)} MB`;
}

function escapeHtmlBasic(s) {
  return String(s || "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function updatePreview() {
  if (!htmlPreview.classList.contains("hidden")) {
    htmlPreview.textContent = editor.innerHTML;
  }
}

// ==================== DRAGGABLE MODALS ====================
function initDraggableModals() {
  document.querySelectorAll(".modal-card").forEach((card) => {
    const header = card.querySelector(".modal-header");
    if (!header || header.dataset.dragInit) return;
    header.dataset.dragInit = "1";
    header.style.cursor = "move";
    let dragging = false;
    let startX = 0;
    let startY = 0;
    let origX = 0;
    let origY = 0;

    header.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || e.target.closest("button, input, select")) return;
      dragging = true;
      startX = e.clientX;
      startY = e.clientY;
      origX = Number(card.dataset.dragX || 0);
      origY = Number(card.dataset.dragY || 0);
      header.setPointerCapture?.(e.pointerId);
      e.preventDefault();
    });
    header.addEventListener("pointermove", (e) => {
      if (!dragging) return;
      const dx = origX + (e.clientX - startX);
      const dy = origY + (e.clientY - startY);
      card.dataset.dragX = String(dx);
      card.dataset.dragY = String(dy);
      card.style.transform = `translate(${dx}px, ${dy}px)`;
    });
    const stop = () => {
      dragging = false;
    };
    header.addEventListener("pointerup", stop);
    header.addEventListener("pointercancel", stop);
  });
}

// ==================== 4-TAB COMPOSE RIBBON ====================
const composeTabs = Array.from(document.querySelectorAll("[data-compose-tab]"));
const composePanels = {
  message: document.getElementById("cr-message"),
  insert: document.getElementById("cr-insert"),
  format: document.getElementById("cr-format"),
  options: document.getElementById("cr-options"),
};

composeTabs.forEach((tab) => {
  tab.addEventListener("click", () => {
    const key = tab.dataset.composeTab;
    composeTabs.forEach((t) => {
      const on = t.dataset.composeTab === key;
      t.classList.toggle("active", on);
      t.setAttribute("aria-selected", on ? "true" : "false");
    });
    for (const [k, panel] of Object.entries(composePanels)) {
      if (panel) panel.classList.toggle("hidden", k !== key);
    }
  });
});

// ==================== BCC & IMPORTANCE CONTROLS ====================
const btnToggleBcc = document.getElementById("btn-toggle-bcc");
const btnQuickBcc = document.getElementById("btn-quick-bcc");
const btnImpHigh = document.getElementById("btn-imp-high");
const btnImpLow = document.getElementById("btn-imp-low");

function setBccVisible(visible, focusField = false) {
  rowBcc.classList.toggle("hidden", !visible);
  btnToggleBcc?.classList.toggle("pressed", visible);
  btnQuickBcc?.classList.toggle("pressed", visible);
  if (visible && focusField) {
    inputBcc.focus();
  }
}

function toggleBcc() {
  const next = rowBcc.classList.contains("hidden");
  setBccVisible(next, next);
}

btnToggleBcc?.addEventListener("click", toggleBcc);
btnQuickBcc?.addEventListener("click", toggleBcc);

function setImportance(level) {
  composeImportance = composeImportance === level ? "normal" : level;
  btnImpHigh?.classList.toggle("pressed", composeImportance === "high");
  btnImpLow?.classList.toggle("pressed", composeImportance === "low");
  if (composeImportance === "high") {
    impBadgeEl.textContent = "! High Importance";
    impBadgeEl.className = "compose-imp-badge imp-high";
  } else if (composeImportance === "low") {
    impBadgeEl.textContent = "↓ Low Importance";
    impBadgeEl.className = "compose-imp-badge imp-low";
  } else {
    impBadgeEl.textContent = "";
    impBadgeEl.className = "compose-imp-badge hidden";
  }
  updateRightStatus();
}

btnImpHigh?.addEventListener("click", () => setImportance("high"));
btnImpLow?.addEventListener("click", () => setImportance("low"));

// ==================== HTML / PLAIN TEXT MODE ====================
const btnFmtHtml = document.getElementById("btn-fmt-html");
const btnFmtPlain = document.getElementById("btn-fmt-plain");

function htmlToPlainText(html) {
  const tmp = document.createElement("div");
  tmp.innerHTML = String(html || "")
    .replace(/<br\s*\/?>/gi, "\n")
    .replace(/<\/(p|div|li|tr|h[1-6])>/gi, "\n");
  return (tmp.textContent || "").replace(/\n{3,}/g, "\n\n").trim();
}

function setBodyFormat(wantHtml) {
  if (wantHtml === composeIsHtml) return;
  if (!wantHtml) {
    const plain = htmlToPlainText(editor.innerHTML);
    if (plain.length > 0 && editor.querySelector("img, table, strong, b, em, i, u, h1, h2, h3, a")) {
      const ok = window.confirm(
        "Switching to Plain Text will remove fonts, colors, lists, tables, and inline pictures. Continue?"
      );
      if (!ok) return;
    }
    destroyResizer();
    plainEditor.value = plain;
    composeIsHtml = false;
    editor.classList.add("hidden");
    htmlPreview.classList.add("hidden");
    plainEditor.classList.remove("hidden");
    plainEditor.focus();
  } else {
    const lines = plainEditor.value.split("\n");
    editor.innerHTML =
      lines.map((l) => `<div>${l ? escapeHtmlBasic(l) : "<br>"}</div>`).join("") || "<div><br></div>";
    composeIsHtml = true;
    plainEditor.classList.add("hidden");
    editor.classList.remove("hidden");
    editor.focus();
  }

  btnFmtHtml?.classList.toggle("pressed", composeIsHtml);
  btnFmtPlain?.classList.toggle("pressed", !composeIsHtml);
  document.querySelectorAll(".compose-toolbar .html-only").forEach((el) => {
    if (el.tagName === "LABEL") {
      el.classList.toggle("is-disabled", !composeIsHtml);
    } else {
      el.disabled = !composeIsHtml;
    }
  });
  updateRightStatus();
  setStatus(composeIsHtml ? "Switched to HTML format" : "Switched to Plain Text format");
}

btnFmtHtml?.addEventListener("click", () => setBodyFormat(true));
btnFmtPlain?.addEventListener("click", () => setBodyFormat(false));

// ==================== RICH TEXT FORMATTING ====================
const FONT_SIZES = [8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36];
const fontSelects = [document.getElementById("fmt-font"), document.getElementById("fmt-font-2")].filter(Boolean);
const sizeSelects = [document.getElementById("fmt-size"), document.getElementById("fmt-size-2")].filter(Boolean);
const colorPickers = [document.getElementById("color-picker"), document.getElementById("color-picker-2")].filter(Boolean);
const hlPickers = [document.getElementById("hl-picker"), document.getElementById("hl-picker-2")].filter(Boolean);

function saveEditorSelection() {
  const sel = window.getSelection();
  if (sel && sel.rangeCount > 0 && editor.contains(sel.anchorNode)) {
    savedEditorRange = sel.getRangeAt(0).cloneRange();
  }
}

function restoreEditorSelection() {
  editor.focus();
  if (savedEditorRange) {
    const sel = window.getSelection();
    if (sel) {
      sel.removeAllRanges();
      sel.addRange(savedEditorRange);
    }
  }
}

editor.addEventListener("keyup", () => {
  saveEditorSelection();
  syncToolbarState();
});
editor.addEventListener("mouseup", () => {
  saveEditorSelection();
  syncToolbarState();
});
document.addEventListener("selectionchange", () => {
  if (document.activeElement === editor) {
    saveEditorSelection();
    syncToolbarState();
  }
});

function applyFontSizePt(pt) {
  if (!composeIsHtml) return;
  const clamped = Math.max(8, Math.min(72, Number(pt) || 11));
  restoreEditorSelection();
  const sel = window.getSelection();
  if (sel && !sel.isCollapsed) {
    document.execCommand("fontSize", false, "7");
    editor.querySelectorAll('font[size="7"]').forEach((el) => {
      const span = document.createElement("span");
      span.style.fontSize = `${clamped}pt`;
      span.innerHTML = el.innerHTML;
      el.replaceWith(span);
    });
  } else {
    document.execCommand("insertHTML", false, `<span style="font-size:${clamped}pt">&#8203;</span>`);
  }
  sizeSelects.forEach((s) => (s.value = String(clamped)));
  updatePreview();
  setStatus(`Applied font size ${clamped}pt`);
}

fontSelects.forEach((selEl) => {
  selEl.addEventListener("change", () => {
    if (!composeIsHtml) return;
    const val = selEl.value;
    fontSelects.forEach((o) => (o.value = val));
    restoreEditorSelection();
    document.execCommand("fontName", false, val);
    updatePreview();
    setStatus(`Applied font ${val}`);
  });
});

sizeSelects.forEach((selEl) => {
  selEl.addEventListener("change", () => {
    applyFontSizePt(Number(selEl.value));
  });
});

document.querySelectorAll("[data-font-step]").forEach((btn) => {
  btn.addEventListener("mousedown", (e) => e.preventDefault());
  btn.addEventListener("click", () => {
    const step = Number(btn.dataset.fontStep || 0);
    const cur = Number(sizeSelects[0]?.value || 11);
    let idx = FONT_SIZES.findIndex((n) => n >= cur);
    if (idx < 0) idx = 3;
    const nextIdx = Math.max(0, Math.min(FONT_SIZES.length - 1, idx + step));
    applyFontSizePt(FONT_SIZES[nextIdx]);
  });
});

document.querySelectorAll(".compose-toolbar [data-cmd]").forEach((btn) => {
  btn.addEventListener("mousedown", (e) => e.preventDefault());
  btn.addEventListener("click", () => {
    if (!composeIsHtml) return;
    const cmd = btn.dataset.cmd;
    const val = btn.dataset.val || null;
    editor.focus();
    document.execCommand(cmd, false, val);
    syncToolbarState();
    updatePreview();
  });
});

document.querySelectorAll(".compose-toolbar [data-style]").forEach((btn) => {
  btn.addEventListener("mousedown", (e) => e.preventDefault());
  btn.addEventListener("click", () => {
    if (!composeIsHtml) return;
    const tag = btn.dataset.style;
    editor.focus();
    document.execCommand("formatBlock", false, `<${tag}>`);
    syncToolbarState();
    updatePreview();
    setStatus(`Applied style: ${tag.toUpperCase()}`);
  });
});

colorPickers.forEach((picker) => {
  picker.addEventListener("input", (e) => {
    if (!composeIsHtml) return;
    const v = e.target.value;
    colorPickers.forEach((o) => (o.value = v));
    restoreEditorSelection();
    document.execCommand("foreColor", false, v);
    updatePreview();
    setStatus(`Applied font color ${v}`);
  });
});

hlPickers.forEach((picker) => {
  picker.addEventListener("input", (e) => {
    if (!composeIsHtml) return;
    const v = e.target.value;
    hlPickers.forEach((o) => (o.value = v));
    restoreEditorSelection();
    if (!document.execCommand("hiliteColor", false, v)) {
      document.execCommand("backColor", false, v);
    }
    updatePreview();
    setStatus(`Applied highlight ${v}`);
  });
});

function syncToolbarState() {
  if (!composeIsHtml) return;
  const cmds = [
    "bold",
    "italic",
    "underline",
    "strikeThrough",
    "subscript",
    "superscript",
    "insertUnorderedList",
    "insertOrderedList",
    "justifyLeft",
    "justifyCenter",
    "justifyRight",
    "justifyFull",
  ];
  for (const cmd of cmds) {
    let active = false;
    try {
      active = document.queryCommandState(cmd);
    } catch (_) {}
    document.querySelectorAll(`.compose-toolbar [data-cmd="${cmd}"]`).forEach((b) => {
      b.classList.toggle("pressed", active);
    });
  }
}

// Insert actions (Link, HR, Date & Time, Table, Signature, Inline Image)
document.getElementById("btn-link")?.addEventListener("click", () => {
  if (!composeIsHtml) return;
  saveEditorSelection();
  const url = window.prompt("Enter URL (https://, http://, or mailto:):", "https://");
  if (!url) return;
  if (!/^(https?:\/\/|mailto:)/i.test(url.trim())) {
    setStatus("Rejected link: only http://, https://, or mailto: allowed.");
    return;
  }
  restoreEditorSelection();
  document.execCommand("createLink", false, url.trim());
  setStatus(`Inserted link: ${url.trim()}`);
  updatePreview();
});

document.getElementById("btn-insert-hr")?.addEventListener("click", () => {
  if (!composeIsHtml) return;
  restoreEditorSelection();
  document.execCommand(
    "insertHTML",
    false,
    '<hr style="border:none;border-top:1px solid #c8c6c4;margin:12px 0;"><p><br></p>'
  );
  updatePreview();
  setStatus("Inserted horizontal line");
});

document.getElementById("btn-insert-datetime")?.addEventListener("click", () => {
  const stamp = new Date().toLocaleString();
  if (composeIsHtml) {
    restoreEditorSelection();
    document.execCommand("insertText", false, stamp);
    updatePreview();
  } else {
    const start = plainEditor.selectionStart || 0;
    const end = plainEditor.selectionEnd || 0;
    plainEditor.setRangeText(stamp, start, end, "end");
  }
  setStatus(`Inserted date/time: ${stamp}`);
});

function insertSignatureNow() {
  const sigText = (composeAppSettings?.options?.default_signature || "").trim();
  if (!sigText) {
    setStatus("No default signature configured — set one in File → Options → Mail → Signatures…");
    return;
  }
  if (composeIsHtml) {
    restoreEditorSelection();
    document.execCommand("insertHTML", false, buildSignatureHtml(sigText));
    updatePreview();
  } else {
    plainEditor.value = `${plainEditor.value}\n\n${sigText}`;
  }
  setStatus("Inserted default signature");
}

// Insert Table Modal
document.getElementById("btn-insert-table")?.addEventListener("click", () => {
  if (!composeIsHtml) return;
  saveEditorSelection();
  itModal.classList.remove("hidden");
  document.getElementById("it-cols")?.focus();
});
document.getElementById("btn-it-close")?.addEventListener("click", () => itModal.classList.add("hidden"));
document.getElementById("btn-it-cancel")?.addEventListener("click", () => itModal.classList.add("hidden"));
document.getElementById("btn-it-ok")?.addEventListener("click", () => {
  const cols = Math.max(1, Math.min(10, Number(document.getElementById("it-cols")?.value || 3)));
  const rows = Math.max(1, Math.min(20, Number(document.getElementById("it-rows")?.value || 3)));
  const withHeader = Boolean(document.getElementById("it-header")?.checked);
  let html =
    '<table style="border-collapse:collapse;width:100%;margin:8px 0;font-size:13px;" border="1" cellpadding="6">';
  for (let r = 0; r < rows; r++) {
    html += "<tr>";
    for (let c = 0; c < cols; c++) {
      if (withHeader && r === 0) {
        html += `<th style="border:1px solid #c8c6c4;background:#f3f2f1;text-align:left;padding:6px 8px;">Header ${c + 1}</th>`;
      } else {
        html += '<td style="border:1px solid #c8c6c4;padding:6px 8px;">&nbsp;</td>';
      }
    }
    html += "</tr>";
  }
  html += "</table><p><br></p>";
  itModal.classList.add("hidden");
  restoreEditorSelection();
  document.execCommand("insertHTML", false, html);
  updatePreview();
  setStatus(`Inserted ${rows}×${cols} table`);
});

// Shared ribbon data-action buttons
document.querySelectorAll("[data-action]").forEach((btn) => {
  btn.addEventListener("click", () => {
    const act = btn.dataset.action;
    if (act === "attach-file") pickAttachmentsFromDialog();
    else if (act === "inline-img") document.getElementById("input-img")?.click();
    else if (act === "insert-sig") insertSignatureNow();
    else if (act === "address-book") openSelectNamesModal("to");
    else if (act === "check-names") runCheckNames({ showModalOnUnresolved: true });
  });
});

// ==================== INTERACTIVE INLINE IMAGE RESIZER ====================
let selectedImg = null;
let resizerEl = null;
let sizeLabelEl = null;

function destroyResizer() {
  if (resizerEl) {
    resizerEl.remove();
    resizerEl = null;
    sizeLabelEl = null;
  }
  selectedImg = null;
}

function positionResizer() {
  if (!selectedImg || !resizerEl) return;
  if (!editor.contains(selectedImg)) {
    destroyResizer();
    return;
  }
  const rect = selectedImg.getBoundingClientRect();
  resizerEl.style.left = `${rect.left}px`;
  resizerEl.style.top = `${rect.top}px`;
  resizerEl.style.width = `${rect.width}px`;
  resizerEl.style.height = `${rect.height}px`;
  if (sizeLabelEl) {
    sizeLabelEl.textContent = `${Math.round(rect.width)}×${Math.round(rect.height)}px`;
  }
}

function applyImageWidth(img, px) {
  const clamped = Math.max(32, Math.min(1600, Math.round(px)));
  img.setAttribute("width", String(clamped));
  img.style.width = `${clamped}px`;
  img.style.height = "auto";
  positionResizer();
  updatePreview();
  setStatus(`Resized inline image to ${clamped}px wide`);
}

function selectImageForResize(img) {
  destroyResizer();
  selectedImg = img;

  const box = document.createElement("div");
  box.className = "img-resizer";

  const bar = document.createElement("div");
  bar.className = "img-resize-bar";

  const label = document.createElement("span");
  label.style.marginRight = "4px";
  sizeLabelEl = label;
  bar.appendChild(label);

  for (const pct of [25, 50, 75, 100]) {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = `${pct}%`;
    b.addEventListener("mousedown", (e) => e.preventDefault());
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      const baseW = img.naturalWidth || img.getBoundingClientRect().width || 400;
      const maxEditorW = Math.max(120, editor.clientWidth - 40);
      const target = pct === 100 ? Math.min(baseW, maxEditorW) : (baseW * pct) / 100;
      applyImageWidth(img, target);
    });
    bar.appendChild(b);
  }

  const handle = document.createElement("div");
  handle.className = "img-resize-handle";
  handle.title = "Drag to resize image";

  handle.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    e.stopPropagation();
    const startX = e.clientX;
    const startWidth = img.getBoundingClientRect().width;
    const onMove = (me) => {
      applyImageWidth(img, startWidth + (me.clientX - startX));
    };
    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  });

  box.appendChild(bar);
  box.appendChild(handle);
  document.body.appendChild(box);
  resizerEl = box;
  positionResizer();
}

editor.addEventListener("click", (e) => {
  if (e.target && e.target.tagName === "IMG") {
    selectImageForResize(e.target);
  } else {
    destroyResizer();
  }
});
editor.addEventListener("scroll", positionResizer);
window.addEventListener("resize", () => {
  positionResizer();
  closeSuggestPopup();
});

// ==================== ATTACHMENTS (PICKER + DRAG & DROP + CHIPS) ====================
function renderAttachments() {
  attListEl.innerHTML = "";
  if (composeAttachments.length === 0) {
    rowAttachments.classList.add("hidden");
    updateRightStatus();
    return;
  }
  rowAttachments.classList.remove("hidden");

  for (const att of composeAttachments) {
    const chip = document.createElement("span");
    chip.className = "compose-att-chip";
    chip.title = `${att.filename} (${formatSize(att.size_bytes)})`;

    const icon = document.createElement("span");
    icon.textContent = "📎";
    const nameEl = document.createElement("span");
    nameEl.className = "compose-att-chip-name";
    nameEl.textContent = att.filename;
    const sizeEl = document.createElement("span");
    sizeEl.className = "compose-att-chip-size";
    sizeEl.textContent = `(${formatSize(att.size_bytes)})`;
    const rmBtn = document.createElement("button");
    rmBtn.type = "button";
    rmBtn.className = "compose-att-chip-rm";
    rmBtn.title = "Remove attachment";
    rmBtn.textContent = "×";
    rmBtn.addEventListener("click", () => {
      composeAttachments = composeAttachments.filter((a) => a.id !== att.id);
      renderAttachments();
      setStatus(`Removed attachment ${att.filename}`);
    });

    chip.append(icon, nameEl, sizeEl, rmBtn);
    attListEl.appendChild(chip);
  }
  updateRightStatus();
}

async function attachFilePaths(paths) {
  if (!paths || paths.length === 0) return;
  let added = 0;
  for (const p of paths) {
    if (!p) continue;
    try {
      const meta = await invoke("inspect_attach_file", { path: String(p) });
      composeAttachments.push(meta);
      added += 1;
    } catch (e) {
      setStatus(`Attach failed: ${e}`);
    }
  }
  if (added > 0) {
    renderAttachments();
    setStatus(`Attached ${added} file${added === 1 ? "" : "s"}`);
  }
}

async function pickAttachmentsFromDialog() {
  try {
    const dialog = window.__TAURI__?.dialog;
    if (dialog && typeof dialog.open === "function") {
      const selected = await dialog.open({ multiple: true, directory: false });
      if (!selected) return;
      const paths = Array.isArray(selected) ? selected : [selected];
      await attachFilePaths(paths);
      return;
    }
  } catch (e) {
    setStatus(`File dialog error: ${e}`);
    return;
  }
  // Fallback HTML file input if dialog plugin unavailable
  const inp = document.createElement("input");
  inp.type = "file";
  inp.multiple = true;
  inp.addEventListener("change", async () => {
    await attachWebFiles(Array.from(inp.files || []));
  });
  inp.click();
}

async function attachWebFiles(files) {
  let added = 0;
  for (const file of files) {
    if (!file) continue;
    if (file.size > 35 * 1024 * 1024) {
      setStatus(`File '${file.name}' exceeds the 35 MB attachment limit.`);
      continue;
    }
    const dataUrl = await blobToDataUrl(file);
    const comma = dataUrl.indexOf(",");
    const b64 = comma >= 0 ? dataUrl.slice(comma + 1) : "";
    composeAttachments.push({
      id: `web-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
      filename: file.name || "attachment.bin",
      mime_type: file.type || "application/octet-stream",
      size_bytes: file.size || 0,
      path: null,
      base64_data: b64,
      source_store_id: null,
      source_msg_nid: null,
      source_att_index: null,
    });
    added += 1;
  }
  if (added > 0) {
    renderAttachments();
    setStatus(`Attached ${added} file${added === 1 ? "" : "s"}`);
  }
}

// Drag-and-drop file attachments (both Tauri native file drop & DOM file drop)
async function setupDragAndDropAttachments() {
  let dragDepth = 0;
  window.addEventListener("dragenter", (e) => {
    if (e.dataTransfer && Array.from(e.dataTransfer.types || []).includes("Files")) {
      dragDepth += 1;
      dropOverlay.classList.remove("hidden");
    }
  });
  window.addEventListener("dragover", (e) => {
    if (e.dataTransfer && Array.from(e.dataTransfer.types || []).includes("Files")) {
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
    }
  });
  window.addEventListener("dragleave", () => {
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) dropOverlay.classList.add("hidden");
  });
  window.addEventListener("drop", async (e) => {
    dragDepth = 0;
    dropOverlay.classList.add("hidden");
    const files = Array.from(e.dataTransfer?.files || []);
    if (files.length > 0) {
      e.preventDefault();
      await attachWebFiles(files);
    }
  });

  // Tauri v2 native webview file drop event (provides real disk paths without base64 copy)
  try {
    const listen = window.__TAURI__?.event?.listen;
    if (typeof listen === "function") {
      await listen("tauri://drag-enter", () => dropOverlay.classList.remove("hidden"));
      await listen("tauri://drag-leave", () => dropOverlay.classList.add("hidden"));
      await listen("tauri://drag-drop", async (event) => {
        dropOverlay.classList.add("hidden");
        const payload = event.payload;
        const paths = Array.isArray(payload) ? payload : payload?.paths || [];
        if (paths.length > 0) {
          await attachFilePaths(paths);
        }
      });
    }
  } catch (_) {}
}

// ==================== RECIPIENT INTELLIGENCE & AUTOCOMPLETE ====================
const AVATAR_PALETTE = [
  "#881798",
  "#d13438",
  "#7a7574",
  "#0078d4",
  "#107c10",
  "#ca5010",
  "#00837a",
  "#5c2e91",
];

function avatarColorFor(address) {
  let hash = 0;
  const s = String(address || "").toLowerCase();
  for (let i = 0; i < s.length; i++) {
    hash = (hash * 31 + s.charCodeAt(i)) | 0;
  }
  return AVATAR_PALETTE[(hash & 0x7fffffff) % AVATAR_PALETTE.length];
}

function initialsFor(entry) {
  const name = String(entry.name || "").replaceAll(",", " ");
  const words = name
    .split(/\s+/)
    .map((w) => w.replace(/^['"()<>]+|['"()<>]+$/g, ""))
    .filter((w) => w.length > 0 && /[A-Za-z0-9]/.test(w[0]));
  if (words.length >= 2) return (words[0][0] + words[words.length - 1][0]).toUpperCase();
  if (words.length === 1) return words[0][0].toUpperCase();
  return (entry.address || "?")[0].toUpperCase();
}

function splitTokens(raw) {
  return String(raw || "")
    .split(/[;,]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

function currentToken(raw) {
  const s = String(raw || "");
  const cut = Math.max(s.lastIndexOf(";"), s.lastIndexOf(","));
  return s.slice(cut + 1).trimStart();
}

function acceptTokenIntoField(raw, address) {
  const s = String(raw || "");
  const cut = Math.max(s.lastIndexOf(";"), s.lastIndexOf(","));
  const head = cut < 0 ? "" : `${s.slice(0, cut + 1).trimEnd()} `;
  return `${head}${address.trim()}; `;
}

function appendAddressesToField(raw, addresses) {
  const existing = new Set(splitTokens(raw).map((a) => extractEmailOnly(a).toLowerCase()));
  let t = String(raw || "").trimEnd();
  if (t.length > 0 && !t.endsWith(";") && !t.endsWith(",")) t += ";";
  for (const a of addresses) {
    const clean = String(a || "").trim();
    const key = extractEmailOnly(clean).toLowerCase();
    if (!clean || existing.has(key)) continue;
    existing.add(key);
    t += `${t.length > 0 ? " " : ""}${clean};`;
  }
  return t.length > 0 ? `${t} ` : "";
}

function extractEmailOnly(raw) {
  const s = String(raw || "").trim();
  const lt = s.lastIndexOf("<");
  const gt = s.lastIndexOf(">");
  if (lt >= 0 && gt > lt) return s.slice(lt + 1, gt).trim();
  return s;
}

function entryWords(s) {
  return String(s || "")
    .toLowerCase()
    .split(/[\s,.@_\-'"()<>]+/)
    .filter(Boolean);
}

function matchesRecipient(entry, query, nameOnly = false) {
  const q = String(query || "").trim().toLowerCase();
  if (!q) return true;
  const name = String(entry.name || "").toLowerCase();
  const nameWords = entryWords(name);
  if (name.startsWith(q) || nameWords.some((w) => w.startsWith(q))) return true;
  const qParts = q.split(/\s+/).filter(Boolean);
  if (qParts.length > 1 && qParts.every((p) => nameWords.some((w) => w.startsWith(p)))) {
    return true;
  }
  if (nameOnly) return false;
  const addr = String(entry.address || "").toLowerCase();
  return addr.startsWith(q) || entryWords(addr).some((w) => w.startsWith(q));
}

function suggestRecipientsLocal(typed, excludeList, max = 8) {
  const skip = new Set((excludeList || []).map((a) => extractEmailOnly(a).toLowerCase()));
  const q = String(typed || "").trim();
  const pool = (recipientDir.merged || []).filter(
    (e) => e.address && !skip.has(e.address.toLowerCase())
  );
  const filtered = q
    ? pool.filter((e) => matchesRecipient(e, q, false))
    : pool.filter((e) => (e.last_used_unix || 0) > 0);
  filtered.sort((a, b) => {
    const ar = (a.last_used_unix || 0) > 0 ? 1 : 0;
    const br = (b.last_used_unix || 0) > 0 ? 1 : 0;
    if (br !== ar) return br - ar;
    if ((b.last_used_unix || 0) !== (a.last_used_unix || 0)) {
      return (b.last_used_unix || 0) - (a.last_used_unix || 0);
    }
    if ((b.uses || 0) !== (a.uses || 0)) return (b.uses || 0) - (a.uses || 0);
    return (a.name || a.address).localeCompare(b.name || b.address);
  });
  return filtered.slice(0, max);
}

let activeSuggestInput = null;
let suggestItems = [];
let suggestIndex = -1;

function closeSuggestPopup() {
  suggestPopup.classList.add("hidden");
  suggestPopup.innerHTML = "";
  activeSuggestInput = null;
  suggestItems = [];
  suggestIndex = -1;
}

function highlightSuggestRow() {
  const rows = suggestPopup.querySelectorAll(".recip-suggest-row");
  rows.forEach((r, i) => {
    r.classList.toggle("active", i === suggestIndex);
    if (i === suggestIndex) r.scrollIntoView({ block: "nearest" });
  });
}

function acceptSuggestItem(entry) {
  if (!activeSuggestInput || !entry) return;
  const target = activeSuggestInput;
  target.value = acceptTokenIntoField(target.value, entry.address);
  closeSuggestPopup();
  target.focus();
  target.setSelectionRange(target.value.length, target.value.length);
}

function openSuggestForInput(inp) {
  if (composeAppSettings?.options?.use_auto_complete_list === false) {
    closeSuggestPopup();
    return;
  }
  const tokens = splitTokens(inp.value);
  const tok = currentToken(inp.value);
  const exclude = tok.length === 0 ? tokens : tokens.slice(0, Math.max(0, tokens.length - 1));
  const matches = suggestRecipientsLocal(tok, exclude, 8);
  if (matches.length === 0) {
    closeSuggestPopup();
    return;
  }

  activeSuggestInput = inp;
  suggestItems = matches;
  suggestIndex = tok.length > 0 ? 0 : -1;

  const rect = inp.getBoundingClientRect();
  suggestPopup.style.left = `${Math.max(8, Math.min(rect.left, window.innerWidth - 380))}px`;
  suggestPopup.style.top = `${rect.bottom + 2}px`;
  suggestPopup.style.width = `${Math.max(360, Math.min(rect.width, 540))}px`;

  suggestPopup.innerHTML = "";
  matches.forEach((entry, idx) => {
    const row = document.createElement("div");
    row.className = `recip-suggest-row${idx === suggestIndex ? " active" : ""}`;
    row.setAttribute("role", "option");

    const avatar = document.createElement("span");
    avatar.className = "recip-avatar";
    avatar.style.background = avatarColorFor(entry.address);
    avatar.textContent = initialsFor(entry);

    const meta = document.createElement("div");
    meta.className = "recip-meta";
    const nameEl = document.createElement("span");
    nameEl.className = "recip-name";
    nameEl.textContent = entry.name?.trim() || entry.address;
    meta.appendChild(nameEl);
    if (entry.name?.trim()) {
      const addrEl = document.createElement("span");
      addrEl.className = "recip-addr";
      addrEl.textContent = entry.address;
      meta.appendChild(addrEl);
    }

    const tag = document.createElement("span");
    tag.className = "recip-source-tag";
    tag.textContent = entry.source === "contact" ? "Contact" : "Recent";

    row.append(avatar, meta, tag);

    if (entry.source === "recent") {
      const rm = document.createElement("button");
      rm.type = "button";
      rm.className = "recip-rm-btn";
      rm.title = "Remove from Auto-Complete list";
      rm.textContent = "✕";
      rm.addEventListener("mousedown", (e) => {
        e.preventDefault();
        e.stopPropagation();
      });
      rm.addEventListener("click", async (e) => {
        e.stopPropagation();
        await invoke("remove_recent_recipient", {
          accountId: inputAccount.value || null,
          address: entry.address,
        }).catch(() => {});
        await refreshRecipientDirectory();
        openSuggestForInput(inp);
      });
      row.appendChild(rm);
    }

    row.addEventListener("mousedown", (e) => {
      e.preventDefault(); // prevent input blur before click
    });
    row.addEventListener("click", () => acceptSuggestItem(entry));
    row.addEventListener("mouseenter", () => {
      suggestIndex = idx;
      highlightSuggestRow();
    });
    suggestPopup.appendChild(row);
  });

  suggestPopup.classList.remove("hidden");
}

function bindRecipientAutocomplete(inp) {
  inp.addEventListener("click", () => openSuggestForInput(inp));
  inp.addEventListener("input", () => openSuggestForInput(inp));
  inp.addEventListener("blur", () => {
    setTimeout(() => {
      if (activeSuggestInput === inp) closeSuggestPopup();
    }, 120);
  });
  inp.addEventListener("keydown", (e) => {
    const isOpen = !suggestPopup.classList.contains("hidden") && activeSuggestInput === inp;
    if (!isOpen) {
      if (e.key === "ArrowDown") {
        openSuggestForInput(inp);
        if (!suggestPopup.classList.contains("hidden")) e.preventDefault();
      }
      return;
    }
    if (e.key === "ArrowDown") {
      e.preventDefault();
      suggestIndex = Math.min(suggestItems.length - 1, suggestIndex + 1);
      highlightSuggestRow();
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      suggestIndex = Math.max(0, suggestIndex - 1);
      highlightSuggestRow();
    } else if (e.key === "Escape") {
      e.preventDefault();
      closeSuggestPopup();
    } else if ((e.key === "Enter" || e.key === "Tab") && suggestIndex >= 0 && suggestItems[suggestIndex]) {
      e.preventDefault();
      acceptSuggestItem(suggestItems[suggestIndex]);
    }
  });
}

bindRecipientAutocomplete(inputTo);
bindRecipientAutocomplete(inputCc);
bindRecipientAutocomplete(inputBcc);

async function refreshRecipientDirectory() {
  try {
    recipientDir = await invoke("get_recipient_directory", {
      accountId: inputAccount.value || null,
    });
  } catch (_) {}
}

inputAccount.addEventListener("change", () => {
  refreshRecipientDirectory();
});

// ==================== SELECT NAMES: CONTACTS MODAL ====================
let snOpenedFor = "to";
let snFiltered = [];
let snSelected = new Set(); // email lowercase
let snLastClickedIdx = -1;

function openSelectNamesModal(targetField = "to") {
  closeSuggestPopup();
  snOpenedFor = targetField;
  snTo.value = inputTo.value;
  snCc.value = inputCc.value;
  snBcc.value = inputBcc.value;
  snSearch.value = "";
  snSelected.clear();
  snLastClickedIdx = -1;

  const acctLabel = recipientDir.account_label || "Mailbox";
  snBook.options[0].textContent = `Contacts - ${acctLabel}`;
  snBook.options[1].textContent = `Recent recipients - ${acctLabel}`;
  snBook.options[2].textContent = `All Contacts & Recent - ${acctLabel}`;
  snBook.value =
    (recipientDir.contacts || []).length > 0
      ? "contacts"
      : (recipientDir.recent || []).length > 0
        ? "recent"
        : "all";

  renderSelectNamesList();
  snModal.classList.remove("hidden");
  snSearch.focus();
}

function renderSelectNamesList() {
  const mode = snBook.value;
  let source = [];
  if (mode === "contacts") source = recipientDir.contacts || [];
  else if (mode === "recent") source = recipientDir.recent || [];
  else source = recipientDir.merged || [];

  const q = snSearch.value.trim();
  const nameOnly = document.querySelector('input[name="sn-mode"]:checked')?.value === "name";
  snFiltered = q
    ? source.filter(
        (e) =>
          matchesRecipient(e, q, nameOnly) ||
          (!nameOnly && (e.address || "").toLowerCase().includes(q.toLowerCase()))
      )
    : [...source];

  snList.innerHTML = "";
  if (snFiltered.length === 0) {
    const empty = document.createElement("div");
    empty.style.padding = "18px";
    empty.style.textAlign = "center";
    empty.className = "muted";
    empty.textContent =
      mode === "contacts"
        ? "No synced contacts yet — switch Address Book to Recent recipients or sync a Microsoft account."
        : "No matching recipients found.";
    snList.appendChild(empty);
  } else {
    snFiltered.forEach((entry, idx) => {
      const key = (entry.address || "").toLowerCase();
      const row = document.createElement("div");
      row.className = `sn-row${snSelected.has(key) ? " selected" : ""}`;
      const shown = entry.name?.trim() || entry.address;
      row.innerHTML = `<span>${escapeHtmlBasic(shown)}</span><span>${escapeHtmlBasic(shown)}</span><span>${escapeHtmlBasic(entry.address)}</span>`;
      row.addEventListener("click", (e) => {
        if (e.shiftKey && snLastClickedIdx >= 0) {
          const lo = Math.min(snLastClickedIdx, idx);
          const hi = Math.max(snLastClickedIdx, idx);
          for (let i = lo; i <= hi; i++) {
            snSelected.add((snFiltered[i].address || "").toLowerCase());
          }
        } else if (e.ctrlKey || e.metaKey) {
          if (snSelected.has(key)) snSelected.delete(key);
          else snSelected.add(key);
        } else {
          snSelected.clear();
          snSelected.add(key);
        }
        snLastClickedIdx = idx;
        renderSelectNamesList();
      });
      row.addEventListener("dblclick", () => {
        snSelected.clear();
        snSelected.add(key);
        addSelectedNamesTo(snOpenedFor);
      });
      snList.appendChild(row);
    });
  }
  snCount.textContent = `${snFiltered.length} entr${snFiltered.length === 1 ? "y" : "ies"} · ${snSelected.size} selected`;
}

function addSelectedNamesTo(field) {
  const chosen = snFiltered
    .filter((e) => snSelected.has((e.address || "").toLowerCase()))
    .map((e) => e.address);
  if (chosen.length === 0) return;
  const target = field === "cc" ? snCc : field === "bcc" ? snBcc : snTo;
  target.value = appendAddressesToField(target.value, chosen);
}

document.getElementById("btn-pick-to")?.addEventListener("click", () => openSelectNamesModal("to"));
document.getElementById("btn-pick-cc")?.addEventListener("click", () => openSelectNamesModal("cc"));
document.getElementById("btn-pick-bcc")?.addEventListener("click", () => openSelectNamesModal("bcc"));
document.getElementById("btn-sn-clear")?.addEventListener("click", () => {
  snSearch.value = "";
  renderSelectNamesList();
  snSearch.focus();
});
snSearch.addEventListener("input", renderSelectNamesList);
snBook.addEventListener("change", renderSelectNamesList);
document.querySelectorAll('input[name="sn-mode"]').forEach((r) =>
  r.addEventListener("change", renderSelectNamesList)
);
document.querySelectorAll(".sn-add-btn").forEach((b) =>
  b.addEventListener("click", () => addSelectedNamesTo(b.dataset.snTarget))
);
snList.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    e.preventDefault();
    addSelectedNamesTo(snOpenedFor);
  }
});
document.getElementById("btn-sn-close")?.addEventListener("click", () => snModal.classList.add("hidden"));
document.getElementById("btn-sn-cancel")?.addEventListener("click", () => snModal.classList.add("hidden"));
document.getElementById("btn-sn-ok")?.addEventListener("click", () => {
  inputTo.value = snTo.value;
  inputCc.value = snCc.value;
  inputBcc.value = snBcc.value;
  if (inputBcc.value.trim()) setBccVisible(true, false);
  snModal.classList.add("hidden");
  setStatus("Updated recipients from Address Book");
});

// ==================== CHECK NAMES (Ctrl+K & PRE-SEND) ====================
function replaceTokenInField(inp, oldToken, newAddress) {
  const parts = splitTokens(inp.value);
  let replaced = false;
  const next = parts.map((p) => {
    if (!replaced && p.toLowerCase() === oldToken.toLowerCase()) {
      replaced = true;
      return newAddress;
    }
    return p;
  });
  inp.value = next.length > 0 ? `${next.join("; ")}; ` : "";
}

function showCheckNamesModal(result) {
  cnBody.innerHTML = "";
  const sections = [
    { label: "To", inp: inputTo, items: result.to?.unresolved || [] },
    { label: "Cc", inp: inputCc, items: result.cc?.unresolved || [] },
    { label: "Bcc", inp: inputBcc, items: result.bcc?.unresolved || [] },
  ];

  let count = 0;
  for (const sec of sections) {
    for (const u of sec.items) {
      count += 1;
      const box = document.createElement("div");
      box.className = "cn-item";

      const hdr = document.createElement("div");
      hdr.className = "cn-item-header";
      hdr.textContent = `${sec.label}: ${u.reason}`;
      box.appendChild(hdr);

      if (u.candidates && u.candidates.length > 0) {
        const list = document.createElement("div");
        list.className = "cn-cand-list";
        for (const c of u.candidates) {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "cn-cand-btn";
          btn.innerHTML = `<strong>${escapeHtmlBasic(c.name || c.address)}</strong><span class="muted">${escapeHtmlBasic(c.address)}</span>`;
          btn.addEventListener("click", async () => {
            replaceTokenInField(sec.inp, u.token, c.address);
            await runCheckNames({ showModalOnUnresolved: true });
          });
          list.appendChild(btn);
        }
        box.appendChild(list);
      } else {
        const hint = document.createElement("div");
        hint.className = "muted";
        hint.style.fontSize = "12px";
        hint.textContent = "Edit this entry into a full email address or select one from the Address Book.";
        box.appendChild(hint);
      }
      cnBody.appendChild(box);
    }
  }

  if (count === 0) {
    cnModal.classList.add("hidden");
    return;
  }
  cnModal.classList.remove("hidden");
}

async function runCheckNames({ showModalOnUnresolved = true } = {}) {
  closeSuggestPopup();
  try {
    const res = await invoke("check_recipient_names", {
      accountId: inputAccount.value || null,
      to: inputTo.value,
      cc: inputCc.value,
      bcc: inputBcc.value,
    });
    if (inputTo.value.trim()) inputTo.value = res.to.resolved_text;
    if (inputCc.value.trim()) inputCc.value = res.cc.resolved_text;
    if (inputBcc.value.trim()) inputBcc.value = res.bcc.resolved_text;

    if (res.total_unresolved > 0) {
      setStatus(
        `Check Names: resolved ${res.total_resolved}, ${res.total_unresolved} unresolved recipient(s).`
      );
      if (showModalOnUnresolved) showCheckNamesModal(res);
      return false;
    }
    cnModal.classList.add("hidden");
    setStatus(
      res.total_resolved > 0
        ? `Check Names: resolved ${res.total_resolved} recipient name(s).`
        : "Check Names: all recipients are valid email addresses."
    );
    return true;
  } catch (e) {
    setStatus(`Check Names error: ${e}`);
    return false;
  }
}

document.getElementById("btn-cn-close")?.addEventListener("click", () => cnModal.classList.add("hidden"));
document.getElementById("btn-cn-done")?.addEventListener("click", () => cnModal.classList.add("hidden"));
document.getElementById("btn-cn-addrbook")?.addEventListener("click", () => {
  cnModal.classList.add("hidden");
  openSelectNamesModal("to");
});

// ==================== INITIAL CONTENT & ACCOUNTS ====================
async function populateAccountsDropdown(preferredStoreId) {
  try {
    const accounts = await invoke("list_accounts");
    accountsList = accounts || [];
    for (const acct of accountsList) {
      const opt = document.createElement("option");
      opt.value = acct.id;
      const provLabel =
        acct.provider === "google"
          ? "Gmail"
          : acct.provider === "microsoft"
            ? "Microsoft"
            : acct.provider;
      const name = (acct.display_name || "").trim();
      const email = (acct.email || "").trim();
      opt.textContent =
        name && name.toLowerCase() !== email.toLowerCase()
          ? `${name} <${email}> (${provLabel})`
          : `${email} (${provLabel})`;
      inputAccount.appendChild(opt);
    }
    if (preferredStoreId && preferredStoreId.startsWith("acct:")) {
      const acctId = preferredStoreId.slice(5);
      if (accountsList.some((a) => a.id === acctId)) {
        inputAccount.value = acctId;
        return;
      }
    }
    if (accountsList.length > 0) {
      inputAccount.value = accountsList[0].id;
    }
  } catch (_) {}
}

function buildSignatureHtml(sigText) {
  const clean = (sigText || "").trim();
  if (!clean) return "";
  return `<div><br></div><div class="oo-signature" style="color:#444;">${escapeHtmlBasic(clean).replaceAll("\n", "<br>")}</div>`;
}

async function maybeLoadInitialContent() {
  initDraggableModals();
  setupDragAndDropAttachments();
  try {
    document.execCommand("defaultParagraphSeparator", false, "div");
  } catch (_) {}

  const params = new URLSearchParams(window.location.search);
  composeStoreId = params.get("store") || null;
  try {
    composeAppSettings = await invoke("get_settings");
  } catch (_) {}
  await populateAccountsDropdown(composeStoreId);

  const opts = composeAppSettings?.options || {};
  if (opts.always_use_default_account && composeAppSettings?.default_account_id) {
    const defOpt = Array.from(inputAccount.options).find(
      (o) => o.value === composeAppSettings.default_account_id
    );
    if (defOpt) inputAccount.value = defOpt.value;
  }

  // Apply default importance from Options → Mail
  if (opts.default_importance === "High") setImportance("high");
  else if (opts.default_importance === "Low") setImportance("low");

  // Load recipient directory for autocomplete & Select Names
  await refreshRecipientDirectory();

  const sigHtml = buildSignatureHtml(opts.default_signature);

  const draftParam = params.get("draft");
  if (draftParam) {
    const msgNid = Number(draftParam);
    if (!Number.isFinite(msgNid)) return;
    try {
      const draft = await invoke("load_draft_for_compose", { storeId: composeStoreId, msgNid });
      editingDraftNid = draft.nid;
      serverDraftId = draft.server_draft_id || null;
      inputTo.value = draft.to || "";
      inputCc.value = draft.cc || "";
      inputBcc.value = draft.bcc || "";
      if (inputBcc.value.trim()) setBccVisible(true, false);
      inputSubject.value = draft.subject || "";
      editor.innerHTML = draft.html || "<p><br></p>";
      composeAttachments = draft.attachments || [];
      renderAttachments();
      setStatus(
        `Loaded draft (${composeAttachments.length} attachment${composeAttachments.length === 1 ? "" : "s"}) — click any inline image to resize.`
      );
      updatePreview();
    } catch (e) {
      setStatus(`Failed loading draft: ${e}`);
    }
    return;
  }

  const mode = params.get("mode");
  const sourceParam = params.get("source");
  if (mode && sourceParam) {
    const msgNid = Number(sourceParam);
    if (!Number.isFinite(msgNid)) return;
    try {
      const prefill = await invoke("load_reply_forward_data", {
        storeId: composeStoreId,
        msgNid,
        mode,
      });
      inputTo.value = prefill.to || "";
      inputCc.value = prefill.cc || "";
      inputBcc.value = prefill.bcc || "";
      if (inputBcc.value.trim()) setBccVisible(true, false);
      inputSubject.value = prefill.subject || "";
      composeInReplyTo = prefill.in_reply_to || null;
      composeReferences = prefill.references || null;
      composeAttachments = prefill.attachments || [];
      renderAttachments();

      const policy = mode === "forward" ? opts.when_forwarding : opts.when_replying;
      if (policy === "Don't include original message") {
        editor.innerHTML = `<div><br></div>${sigHtml}`;
      } else {
        editor.innerHTML = `${sigHtml ? `<div><br></div>${sigHtml}` : ""}${prefill.html || "<div><br></div>"}`;
      }
      if (mode === "forward") inputTo.focus();
      else editor.focus();

      const attNote =
        composeAttachments.length > 0
          ? ` with ${composeAttachments.length} preserved attachment(s)`
          : "";
      setStatus(`Prepared ${mode}${attNote}.`);
      updatePreview();
    } catch (e) {
      setStatus(`Failed loading ${mode}: ${e}`);
    }
    return;
  }

  if (opts.compose_format === "Plain Text") {
    setBodyFormat(false);
    if (opts.default_signature) plainEditor.value = `\n\n${opts.default_signature.trim()}`;
  } else if (sigHtml) {
    editor.innerHTML = `<div><br></div>${sigHtml}`;
    updatePreview();
  }
  const toParam = params.get("to");
  if (toParam && toParam.trim()) {
    inputTo.value = toParam.trim();
    inputSubject.focus();
  }
  updateRightStatus();
}

// ==================== INLINE IMAGE PASTE / UPLOAD ====================
function blobToDataUrl(blob) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ""));
    reader.onerror = () => reject(reader.error || new Error("FileReader failed"));
    reader.readAsDataURL(blob);
  });
}

function waitForImageLoad(img) {
  if (img.complete && img.naturalWidth > 0) return Promise.resolve();
  return new Promise((resolve) => {
    const done = () => {
      img.removeEventListener("load", done);
      img.removeEventListener("error", done);
      resolve();
    };
    img.addEventListener("load", done, { once: true });
    img.addEventListener("error", done, { once: true });
  });
}

async function convertBlobImgElement(img) {
  const src = img.getAttribute("src") || "";
  if (!src.startsWith("blob:")) return false;

  let dataUrl = null;
  try {
    const resp = await fetch(src);
    if (resp.ok) {
      const blob = await resp.blob();
      if (blob && blob.size > 0) {
        const candidate = await blobToDataUrl(blob);
        if (/^data:image\/[a-zA-Z0-9.+-]+;base64,/.test(candidate)) {
          dataUrl = candidate;
        }
      }
    }
  } catch (_) {}

  if (!dataUrl) {
    await waitForImageLoad(img);
    if (img.naturalWidth > 0 && img.naturalHeight > 0) {
      const canvas = document.createElement("canvas");
      canvas.width = img.naturalWidth;
      canvas.height = img.naturalHeight;
      const ctx = canvas.getContext("2d");
      if (ctx) {
        ctx.drawImage(img, 0, 0);
        dataUrl = canvas.toDataURL("image/png");
      }
    }
  }

  if (!dataUrl) return false;
  img.setAttribute("src", dataUrl);
  if (!img.dataset.filename) {
    img.dataset.filename = "clipboard-image.png";
  }
  return true;
}

async function normalizeBlobImagesInEditor() {
  const blobImgs = Array.from(editor.querySelectorAll('img[src^="blob:"]'));
  let converted = 0;
  for (const img of blobImgs) {
    if (await convertBlobImgElement(img)) converted += 1;
  }
  if (converted > 0) updatePreview();
  return converted;
}

function insertImageBlob(blob, label) {
  if (!composeIsHtml) {
    setStatus("Switch to HTML format to insert inline images (or use Attach File).");
    return;
  }
  const reader = new FileReader();
  reader.onload = () => {
    restoreEditorSelection();
    const img = document.createElement("img");
    img.src = reader.result;
    img.alt = label || "Inline image";
    img.dataset.filename = label || "pasted-image.png";
    const sel = window.getSelection();
    if (sel && sel.rangeCount > 0 && editor.contains(sel.anchorNode)) {
      const range = sel.getRangeAt(0);
      range.deleteContents();
      range.insertNode(img);
      range.setStartAfter(img);
      range.collapse(true);
      sel.removeAllRanges();
      sel.addRange(range);
    } else {
      editor.appendChild(img);
    }
    img.onload = () => selectImageForResize(img);
    setStatus(
      `Inserted inline image (${blob.type || "image"}, ${formatSize(blob.size)}) — drag corner handle or click % presets to resize`
    );
    updatePreview();
  };
  reader.readAsDataURL(blob);
}

editor.addEventListener("paste", (e) => {
  const dt = e.clipboardData;
  if (!dt) return;
  const items = Array.from(dt.items || []);
  const files = Array.from(dt.files || []);

  for (const item of items) {
    if (item.type && item.type.startsWith("image/")) {
      const file = item.getAsFile();
      if (file) {
        e.preventDefault();
        insertImageBlob(file, file.name || "clipboard-image.png");
        return;
      }
    }
  }
  for (const file of files) {
    if (file.type && file.type.startsWith("image/")) {
      e.preventDefault();
      insertImageBlob(file, file.name || "clipboard-image.png");
      return;
    }
  }

  setTimeout(async () => {
    const n = await normalizeBlobImagesInEditor();
    if (n > 0) {
      const imgs = editor.querySelectorAll("img");
      const lastImg = imgs[imgs.length - 1];
      if (lastImg) selectImageForResize(lastImg);
      setStatus(`Converted ${n} pasted inline image(s) to data URI`);
    }
    updatePreview();
  }, 30);
});

document.getElementById("input-img")?.addEventListener("change", (e) => {
  const file = e.target.files?.[0];
  if (file) insertImageBlob(file, file.name);
  e.target.value = "";
});

// ==================== GLOBAL KEYBOARD SHORTCUTS ====================
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    destroyResizer();
    if (!suggestPopup.classList.contains("hidden")) {
      closeSuggestPopup();
      return;
    }
    snModal.classList.add("hidden");
    cnModal.classList.add("hidden");
    itModal.classList.add("hidden");
    return;
  }
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    runCheckNames({ showModalOnUnresolved: true });
    return;
  }
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
    e.preventDefault();
    document.getElementById("btn-save-draft")?.click();
    return;
  }
  if (
    (e.ctrlKey || e.metaKey) &&
    e.key === "Enter" &&
    composeAppSettings?.options?.ctrl_enter_sends !== false &&
    snModal.classList.contains("hidden") &&
    cnModal.classList.contains("hidden") &&
    itModal.classList.contains("hidden")
  ) {
    e.preventDefault();
    btnSend.click();
  }
});

editor.addEventListener("input", () => {
  positionResizer();
  updatePreview();
});

document.getElementById("btn-discard")?.addEventListener("click", () => {
  invoke("close_compose_window").catch(() => {
    try {
      window.close();
    } catch (_) {}
  });
});

document.getElementById("btn-toggle-html")?.addEventListener("click", () => {
  if (!composeIsHtml) return;
  htmlPreview.classList.toggle("hidden");
  document
    .getElementById("btn-toggle-html")
    ?.classList.toggle("pressed", !htmlPreview.classList.contains("hidden"));
  updatePreview();
});

// ==================== SAVE DRAFT & SEND ====================
async function collectOutgoingPayload() {
  destroyResizer();
  if (!composeIsHtml) {
    return {
      html: "",
      plainText: plainEditor.value,
      inlineImages: [],
    };
  }
  await normalizeBlobImagesInEditor();
  const clone = editor.cloneNode(true);
  const inlineImages = [];
  let idx = 0;

  clone.querySelectorAll("p").forEach((p) => {
    if (!p.style.margin && !p.style.marginTop && !p.style.marginBottom) {
      p.style.margin = "0";
    }
  });
  clone.querySelectorAll("img").forEach((img) => {
    const src = img.getAttribute("src") || "";
    const m = src.match(/^data:(image\/[a-zA-Z0-9.+-]+);base64,(.+)$/);
    if (m) {
      idx += 1;
      const mime = m[1];
      const ext = mime.split("/")[1]?.replace("jpeg", "jpg") || "png";
      const cid = `compose-img-${Date.now()}-${idx}@openoutlook.local`;
      const filename = img.dataset.filename || `inline-${idx}.${ext}`;
      inlineImages.push({
        filename,
        cid,
        base64_data: m[2],
      });
      img.setAttribute("src", `cid:${cid}`);
    }
  });
  return {
    html: clone.innerHTML,
    plainText: htmlToPlainText(clone.innerHTML),
    inlineImages,
  };
}

let isSavingDraft = false;
document.getElementById("btn-save-draft")?.addEventListener("click", async () => {
  if (isSavingDraft) return;
  isSavingDraft = true;
  setStatus("Saving draft…");
  try {
    const { html, plainText, inlineImages } = await collectOutgoingPayload();
    const res = await invoke("save_compose_draft", {
      accountId: inputAccount.value || null,
      storeId: composeStoreId,
      to: inputTo.value,
      cc: inputCc.value,
      bcc: inputBcc.value,
      subject: inputSubject.value,
      html,
      plainText,
      isHtml: composeIsHtml,
      importance: composeImportance,
      inlineImages,
      attachments: composeAttachments,
      replaceDraftNid: editingDraftNid,
      serverDraftId,
    });
    if (res.saved && res.nid != null) editingDraftNid = res.nid;
    if (res.server_draft_id) serverDraftId = res.server_draft_id;
    setStatus(res.message);
  } catch (e) {
    setStatus(`Save draft failed: ${e}`);
  } finally {
    isSavingDraft = false;
  }
});

let isSending = false;
btnSend.addEventListener("click", async () => {
  if (isSending) return;

  // 1. Pre-send Check Names (always resolves display names & catches unresolved recipients!)
  const hasAnyRecip =
    inputTo.value.trim() || inputCc.value.trim() || inputBcc.value.trim();
  if (!hasAnyRecip) {
    setStatus("Enter at least one recipient in To, Cc, or Bcc before sending.");
    inputTo.focus();
    return;
  }
  const namesOk = await runCheckNames({ showModalOnUnresolved: true });
  if (!namesOk) {
    setStatus("Resolve highlighted recipient names before sending.");
    return;
  }

  // 2. Optional missing-attachment reminder (Options → Mail → Warn when sending message missing attachment)
  if (
    composeAppSettings?.options?.warn_missing_attachment &&
    composeAttachments.length === 0
  ) {
    const textForCheck = (
      (inputSubject.value || "") +
      " " +
      (composeIsHtml ? htmlToPlainText(editor.innerHTML) : plainEditor.value)
    ).toLowerCase();
    if (/\b(attach(?:ed|ing|ment|ments)?|enclosed)\b/.test(textForCheck)) {
      const ok = window.confirm(
        "Your message mentions an attachment, but no files are attached. Send anyway?"
      );
      if (!ok) return;
    }
  }

  // 3. Warn early if sending via Gmail and attachments exceed 25 MB
  const chosenAcct = accountsList.find((a) => a.id === inputAccount.value);
  if (chosenAcct && chosenAcct.provider === "google") {
    const rawTotal = composeAttachments.reduce((s, a) => s + (a.size_bytes || 0), 0);
    if (rawTotal > 18.5 * 1024 * 1024) {
      setStatus(
        `Warning: Gmail enforces a 25 MB encoded MIME limit (attachments are ${formatSize(rawTotal)} before base64).`
      );
    }
  }

  isSending = true;
  btnSend.disabled = true;
  const origLabel = btnSendLabel ? btnSendLabel.textContent : btnSend.textContent;
  if (btnSendLabel) btnSendLabel.textContent = "Sending…";
  setStatus(
    composeAttachments.some((a) => (a.size_bytes || 0) > 3 * 1024 * 1024)
      ? "Uploading large attachment(s) & sending message…"
      : "Sending message…"
  );

  try {
    const { html, plainText, inlineImages } = await collectOutgoingPayload();
    const res = await invoke("send_compose_message", {
      accountId: inputAccount.value || null,
      to: inputTo.value,
      cc: inputCc.value,
      bcc: inputBcc.value,
      subject: inputSubject.value,
      html,
      plainText,
      isHtml: composeIsHtml,
      importance: composeImportance,
      inReplyTo: composeInReplyTo,
      references: composeReferences,
      inlineImages,
      attachments: composeAttachments,
      replaceDraftNid: editingDraftNid,
      serverDraftId,
    });
    setStatus(res.message);
    if (res.ok) {
      try {
        window.close();
      } catch (_) {}
      return;
    }
  } catch (e) {
    setStatus(`Send failed: ${e}`);
  }
  isSending = false;
  btnSend.disabled = false;
  if (btnSendLabel) btnSendLabel.textContent = origLabel;
});

maybeLoadInitialContent();
