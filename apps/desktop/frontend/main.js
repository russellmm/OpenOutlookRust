const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const dialog = window.__TAURI__.dialog;

// ==================== DOM REFERENCES ====================
const elFolderTree = document.getElementById("folder-tree");
const elMsgList = document.getElementById("message-list");
const elColHeader = document.getElementById("msg-col-header");
const elChkSelectAll = document.getElementById("chk-select-all");
const elSpamBar = document.getElementById("spam-infobar");
const elSpamBarText = document.getElementById("spam-infobar-text");

const elReaderUtility = document.getElementById("reader-utility-bar");
const elBtnPlainText = document.getElementById("btn-toggle-plaintext");
const elBtnOpenPopout = document.getElementById("btn-open-popout");
const elBtnEditDraft = document.getElementById("btn-edit-draft");
const elLoadMoreBar = document.getElementById("load-more-bar");
const elBtnLoadMore = document.getElementById("btn-load-more");
const elReaderHeader = document.getElementById("reader-header");
const elReaderFrame = document.getElementById("reader-frame");
wireEmailFrameLinks(elReaderFrame, () => activeMsgStoreId || activeStoreId);
const elReaderPlainText = document.getElementById("reader-plaintext");
const elReaderPlaceholder = document.getElementById("reader-placeholder");

const elHdrSubject = document.getElementById("hdr-subject");
const elHdrAvatar = document.getElementById("hdr-avatar");
const elHdrFrom = document.getElementById("hdr-from");
const elHdrTo = document.getElementById("hdr-to");
const elHdrDate = document.getElementById("hdr-date");
const elHdrAtts = document.getElementById("hdr-attachments");
const elTrustBanner = document.getElementById("trust-banner");
const elTrustText = document.getElementById("trust-text");
const elJunkBar = document.getElementById("junk-bar");
const elJunkSummary = document.getElementById("junk-summary");

const elSearchInput = document.getElementById("search-input");
const elSearchScope = document.getElementById("search-scope");
const elBtnSearchClear = document.getElementById("btn-search-clear");

const elStatusLeft = document.getElementById("status-left");
const elStatusItems = document.getElementById("status-items");
const elStatusSync = document.getElementById("status-sync");
const elZoomSlider = document.getElementById("reader-zoom");
const elZoomPct = document.getElementById("reader-zoom-pct");

const elBackstage = document.getElementById("backstage");
const elPopupMenu = document.getElementById("popup-menu");
const elDiagLog = document.getElementById("diag-log");
const elBadgeStore = document.getElementById("badge-store");
const elBadgeEnv = document.getElementById("badge-env");
const elBadgeSingle = document.getElementById("badge-single");

// ==================== APPLICATION STATE ====================
let mountedStores = []; // Vec<MountedStoreTree> — all open accounts & PSTs simultaneously!
let connectedAccounts = [];
let activeStoreId = null;
let activeFolderNid = null;
let activeFolderName = "";
let activeMessages = []; // Each item carries `_store_id`
let activeMsgNid = null;
let activeMsgStoreId = null;
let activeRenderedMsg = null;
let activeSearchQuery = "";
let cachedContacts = [];
let cachedEnvInfo = null;

// Outlook UI preferences (persisted)
let uiTheme = localStorage.getItem("oo.theme") || "light";
let listDensity = localStorage.getItem("oo.density") || "grid"; // "grid" | "compact"
let listFilter = "all"; // "all" | "unread" | "flagged"
let sortField = localStorage.getItem("oo.sortField") || "date";
let sortDir = localStorage.getItem("oo.sortDir") || "desc";
let groupByDate = (localStorage.getItem("oo.groupByDate") ?? "true") === "true";
let showPlainText = false;
let readerZoom = Number(localStorage.getItem("oo.readerZoom")) || 100;

const checkedNids = new Set();
const spamHitNids = new Set();
const spamHitReasons = new Map(); // nid -> reason tooltip text
const lastSpamCheckAt = new Map(); // `${storeId}:${folderNid}` -> epoch ms
let selectionAnchorNid = null;
let shiftDragState = null;
let suppressNextRowClickUntil = 0;
const collapsedGroups = new Set();
const collapsedStores = new Set(
  (() => {
    try {
      const saved = JSON.parse(localStorage.getItem("oo.collapsedStores") || "[]");
      return Array.isArray(saved) ? saved : [];
    } catch (_) {
      return [];
    }
  })()
);

function saveCollapsedStores() {
  localStorage.setItem("oo.collapsedStores", JSON.stringify(Array.from(collapsedStores)));
}

// Folders whose subfolders are hidden, as `${storeId}|${nid}` (remembered like Outlook's folder pane).
const collapsedFolders = new Set(
  (() => {
    try {
      const saved = JSON.parse(localStorage.getItem("oo.collapsedFolders") || "[]");
      return Array.isArray(saved) ? saved : [];
    } catch (_) {
      return [];
    }
  })()
);

function saveCollapsedFolders() {
  localStorage.setItem("oo.collapsedFolders", JSON.stringify(Array.from(collapsedFolders)));
}

function toggleFolderCollapsed(storeId, nid) {
  const key = `${storeId}|${nid}`;
  if (collapsedFolders.has(key)) collapsedFolders.delete(key);
  else collapsedFolders.add(key);
  saveCollapsedFolders();
  renderFolderTree();
}

// Collapse (or expand) every folder of a store that has subfolders.
function setAllFoldersCollapsed(store, collapsed) {
  for (const f of flattenFolders(store.folders, 0, [], store.store_id, store.ipm_root || 0)) {
    const key = `${store.store_id}|${f.nid}`;
    if (collapsed && f.hasChildren) collapsedFolders.add(key);
    else collapsedFolders.delete(key);
  }
  saveCollapsedFolders();
  renderFolderTree();
}

function getActiveStore() {
  return mountedStores.find((s) => s.store_id === activeStoreId) || mountedStores[0] || null;
}

function getStoreById(storeId) {
  return mountedStores.find((s) => s.store_id === storeId) || null;
}

// ==================== STATUS & DIAGNOSTICS LOG ====================
function setStatus(msg) {
  elStatusLeft.textContent = msg;
}

function log(msg, level = "info") {
  const ts = new Date().toLocaleTimeString();
  const div = document.createElement("div");
  div.className = `log-line ${level}`;
  div.textContent = `[${ts}] ${msg}`;
  if (elDiagLog) {
    elDiagLog.appendChild(div);
    elDiagLog.scrollTop = elDiagLog.scrollHeight;
  }
  setStatus(msg);
}

// ==================== THEME, TEXT SIZE & ZOOM ====================
let cachedAppSettings = null;
let markReadTimer = null;
// Reading-pane loads: each openMessage call gets a sequence number; only the
// newest one is read and shown, and at most one read_message runs at a time,
// so arrowing quickly through the list never queues up stale reads.
let readSeq = 0;
let readInFlight = null;
// The message actually shown in the reading pane (not just highlighted).
let shownMsgNid = null;
let shownMsgStoreId = null;

function applyTheme(theme) {
  uiTheme = theme === "dark" ? "dark" : "light";
  if (uiTheme === "dark") {
    document.documentElement.setAttribute("data-theme", "dark");
  } else {
    document.documentElement.removeAttribute("data-theme");
  }
  localStorage.setItem("oo.theme", uiTheme);
  const lbl = document.getElementById("theme-top-label");
  if (lbl) lbl.textContent = uiTheme === "dark" ? "Dark" : "Light";
  const bsSel = document.getElementById("bs-theme-select");
  if (bsSel && bsSel.value !== uiTheme) bsSel.value = uiTheme;
}

function applyTextSize(size) {
  const clean = size === "small" || size === "large" ? size : "normal";
  if (clean === "normal") {
    document.documentElement.removeAttribute("data-text-size");
  } else {
    document.documentElement.setAttribute("data-text-size", clean);
  }
}

function applyRuntimeOptions(settings) {
  if (!settings) return;
  cachedAppSettings = settings;
  const o = settings.options || {};
  if (o.theme === "dark" || o.theme === "light") {
    applyTheme(o.theme);
  }
  applyTextSize(o.text_size || "normal");
  const scopeSel = document.getElementById("search-scope");
  if (scopeSel && o.default_search_scope && ["all", "folder", "body"].includes(o.default_search_scope)) {
    scopeSel.value = o.default_search_scope;
  }
}

function applyReaderZoom(pct) {
  readerZoom = Math.max(50, Math.min(200, Math.round((Number(pct) || 100) / 5) * 5));
  localStorage.setItem("oo.readerZoom", String(readerZoom));
  elZoomSlider.value = String(readerZoom);
  elZoomPct.textContent = `${readerZoom}%`;
  const scale = readerZoom / 100;
  if (scale === 1) {
    elReaderFrame.style.transform = "";
    elReaderFrame.style.width = "100%";
    elReaderFrame.style.height = "100%";
    if (elReaderPlainText) elReaderPlainText.style.fontSize = "";
  } else {
    elReaderFrame.style.transform = `scale(${scale})`;
    elReaderFrame.style.width = `${(100 / scale).toFixed(2)}%`;
    elReaderFrame.style.height = `${(100 / scale).toFixed(2)}%`;
    if (elReaderPlainText) elReaderPlainText.style.fontSize = `${(13 * scale).toFixed(1)}px`;
  }
}

// ==================== FLOATING POPUP MENU ====================
function closePopupMenu() {
  elPopupMenu.classList.add("hidden");
  elPopupMenu.innerHTML = "";
}

function renderPopupMenuItems(items) {
  elPopupMenu.innerHTML = "";
  for (const item of items) {
    if (item.sep) {
      const sep = document.createElement("div");
      sep.className = "popup-menu-sep";
      elPopupMenu.appendChild(sep);
      continue;
    }
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "popup-menu-item" + (item.active ? " active" : "");
    if (item.disabled) {
      btn.disabled = true;
      btn.style.opacity = "0.45";
      btn.style.cursor = "default";
    }
    if (item.danger) {
      btn.style.color = "var(--danger)";
    }
    btn.textContent = item.label;
    if (item.right) {
      const sp = document.createElement("span");
      sp.style.fontSize = "11px";
      sp.style.opacity = "0.7";
      sp.textContent = item.right;
      btn.appendChild(sp);
    }
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      if (item.disabled) return;
      closePopupMenu();
      item.onClick();
    });
    elPopupMenu.appendChild(btn);
  }
}

function openPopupMenu(anchorEl, items) {
  renderPopupMenuItems(items);
  elPopupMenu.classList.remove("hidden");
  const rect = anchorEl.getBoundingClientRect();
  const menuW = Math.max(195, elPopupMenu.offsetWidth);
  const left = Math.min(window.innerWidth - menuW - 8, Math.max(6, rect.left));
  const top = Math.min(window.innerHeight - elPopupMenu.offsetHeight - 8, rect.bottom + 3);
  elPopupMenu.style.left = `${left}px`;
  elPopupMenu.style.top = `${Math.max(6, top)}px`;
}

function openContextMenuAt(clientX, clientY, items) {
  renderPopupMenuItems(items);
  elPopupMenu.classList.remove("hidden");
  const menuW = Math.max(205, elPopupMenu.offsetWidth);
  const menuH = elPopupMenu.offsetHeight;
  const left = Math.min(window.innerWidth - menuW - 8, Math.max(6, clientX));
  const top = Math.min(window.innerHeight - menuH - 8, Math.max(6, clientY));
  elPopupMenu.style.left = `${left}px`;
  elPopupMenu.style.top = `${top}px`;
}

document.addEventListener("click", (e) => {
  if (!elPopupMenu.classList.contains("hidden") && !elPopupMenu.contains(e.target)) {
    closePopupMenu();
  }
});

// ==================== CLASSIC RIBBON TABS & BACKSTAGE ====================
let lastMailRibbonTab = "home";
let activeMainView = "mail";

function switchRibbonTab(tabId) {
  if (["home", "send", "folder", "view", "help"].includes(tabId)) {
    lastMailRibbonTab = tabId;
  }
  document.querySelectorAll(".ribbon-tab[data-ribbon]").forEach((t) => {
    t.classList.toggle("active", t.dataset.ribbon === tabId);
  });
  document.querySelectorAll(".ribbon-panel").forEach((p) => {
    p.classList.toggle("hidden", p.id !== `rib-${tabId}`);
  });
}

function syncRibbonForModule(mod) {
  const effective = mod === "calendar" ? "calendar" : mod === "people" ? "people" : "mail";
  document.querySelectorAll(".ribbon-tab[data-mod]").forEach((t) => {
    t.classList.toggle("hidden", t.dataset.mod !== effective);
  });
  if (effective === "calendar") {
    switchRibbonTab("cal-home");
  } else if (effective === "people") {
    switchRibbonTab("ppl-home");
  } else {
    switchRibbonTab(lastMailRibbonTab || "home");
  }
}

function openBackstage(section = "accounts") {
  elBackstage.classList.remove("hidden");
  switchBackstageSection(section);
  refreshAccountsView();
}

function closeBackstage() {
  elBackstage.classList.add("hidden");
}

function switchBackstageSection(section) {
  document.querySelectorAll(".backstage-nav-btn[data-bs]").forEach((b) => {
    b.classList.toggle("active", b.dataset.bs === section);
  });
  document.querySelectorAll(".backstage-section").forEach((s) => {
    s.classList.toggle("hidden", s.id !== `bs-${section}`);
  });
  if (section === "security") {
    refreshJunkSecurityView();
  } else if (section === "saveas" || section === "attachments" || section === "print") {
    refreshBackstageMessagePages();
  } else if (section === "officeaccount") {
    refreshOfficeAccountPage();
  }
}

function switchMainView(view) {
  activeMainView = view;
  document.querySelectorAll(".rail-btn[data-view]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.view === view);
  });
  if (view === "flagged") {
    syncRibbonForModule("mail");
    document.getElementById("view-mail").classList.remove("hidden");
    document.getElementById("view-calendar").classList.add("hidden");
    document.getElementById("view-people").classList.add("hidden");
    listFilter = "flagged";
    syncFilterTabsUI();
    renderMessageList();
    setStatus("Showing flagged follow-up messages");
    return;
  }
  if (view === "mail" && listFilter === "flagged") {
    listFilter = "all";
    syncFilterTabsUI();
    renderMessageList();
  }
  syncRibbonForModule(view);
  document.getElementById("view-mail").classList.toggle("hidden", view !== "mail");
  document.getElementById("view-calendar").classList.toggle("hidden", view !== "calendar");
  document.getElementById("view-people").classList.toggle("hidden", view !== "people");
  if (view === "calendar") window.OOCalendar?.onActivate();
  if (view === "people") window.OOPeople?.onActivate();
}

// ==================== RESIZABLE SPLIT PANES ====================
function getMaxFoldersWidth() {
  return Math.max(200, Math.min(520, window.innerWidth - 520));
}

function getMaxListWidth() {
  const foldersPane = document.getElementById("pane-folders");
  const fW =
    foldersPane && !foldersPane.classList.contains("hidden")
      ? foldersPane.getBoundingClientRect().width || 226
      : 0;
  return Math.max(360, window.innerWidth - 46 - fW - 220);
}

function initResizablePanes() {
  const root = document.documentElement;
  const savedFolders = Number(localStorage.getItem("oo.foldersWidth"));
  const savedList = Number(localStorage.getItem("oo.listWidth"));
  if (savedFolders >= 150) {
    root.style.setProperty("--w-folders", `${Math.min(savedFolders, getMaxFoldersWidth())}px`);
  }
  if (savedList >= 280) {
    root.style.setProperty("--w-list", `${Math.min(savedList, getMaxListWidth())}px`);
  }

  function wireSplitter(splitterId, paneId, cssVar, minW, getMaxW, storageKey) {
    const splitter = document.getElementById(splitterId);
    const pane = document.getElementById(paneId);
    if (!splitter || !pane) return;

    splitter.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      const startX = e.clientX;
      const startW = pane.getBoundingClientRect().width;
      splitter.classList.add("dragging");
      document.body.classList.add("resizing-panes");

      const onMove = (ev) => {
        const maxW = typeof getMaxW === "function" ? getMaxW() : getMaxW;
        const nextW = Math.round(Math.max(minW, Math.min(maxW, startW + (ev.clientX - startX))));
        root.style.setProperty(cssVar, `${nextW}px`);
      };
      const onEnd = () => {
        splitter.classList.remove("dragging");
        document.body.classList.remove("resizing-panes");
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onEnd);
        window.removeEventListener("pointercancel", onEnd);
        const finalW = Math.round(pane.getBoundingClientRect().width);
        localStorage.setItem(storageKey, String(finalW));
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onEnd);
      window.addEventListener("pointercancel", onEnd);
    });
  }

  wireSplitter("split-folders-list", "pane-folders", "--w-folders", 150, getMaxFoldersWidth, "oo.foldersWidth");
  wireSplitter("split-list-reader", "pane-list", "--w-list", 280, getMaxListWidth, "oo.listWidth");

  window.addEventListener("resize", () => {
    const curList = Number.parseInt(getComputedStyle(root).getPropertyValue("--w-list"), 10);
    const maxL = getMaxListWidth();
    if (Number.isFinite(curList) && curList > maxL) {
      root.style.setProperty("--w-list", `${maxL}px`);
    }
  });
}

// ==================== FORMATTERS & HELPERS ====================
function formatBytes(n) {
  if (!n || n <= 0) return "";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KB`;
  if (n < 1024 * 1024 * 1024) {
    const mb = n / (1024 * 1024);
    return mb >= 100 ? `${Math.round(mb)} MB` : `${mb.toFixed(1)} MB`;
  }
  return `${(n / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

function formatReaderDate(isoStr) {
  if (!isoStr) return "";
  const d = new Date(isoStr);
  if (Number.isNaN(d.getTime())) return isoStr;
  const weekday = d.toLocaleDateString(undefined, { weekday: "short" });
  const mo = d.getMonth() + 1;
  const da = d.getDate();
  const yr = d.getFullYear();
  let hr = d.getHours();
  const mn = String(d.getMinutes()).padStart(2, "0");
  const ampm = hr >= 12 ? "PM" : "AM";
  hr = hr % 12 || 12;
  return `${weekday} ${mo}/${da}/${yr} ${hr}:${mn} ${ampm}`;
}

function avatarColor(str) {
  const palette = ["#5b3b8c", "#0f6cbd", "#038387", "#498205", "#ca5010", "#a4262c", "#8764b8", "#004e8c"];
  let hash = 0;
  for (let i = 0; i < str.length; i++) {
    hash = ((hash << 5) - hash + str.charCodeAt(i)) | 0;
  }
  return palette[Math.abs(hash) % palette.length];
}

function initialsFrom(name, email) {
  const raw = (name || email || "?").replace(/["<>]/g, "").trim();
  const parts = raw.split(/\s+/).filter(Boolean);
  if (parts.length >= 2) {
    return (parts[0][0] + parts[parts.length - 1][0]).toUpperCase();
  }
  return raw.slice(0, 2).toUpperCase() || "?";
}

function isRowUnread(row) {
  if (typeof row.is_read === "boolean") return !row.is_read;
  return (row.flags & 0x01) === 0;
}

function getEffectiveTargetNids() {
  if (checkedNids.size > 0) return Array.from(checkedNids);
  if (activeMsgNid !== null) return [activeMsgNid];
  return [];
}

function getEffectiveTargetStoreId() {
  return activeMsgStoreId || activeStoreId;
}

// ==================== SORTING & FILTERING ====================
const SORT_LABELS = {
  date: "By date",
  sender: "By From",
  subject: "By Subject",
  folder: "By In Folder",
  size: "By Size",
  unread: "By Unread",
  flagged: "By Flagged",
};

function syncSortUI() {
  document.getElementById("sort-menu-label").textContent = SORT_LABELS[sortField] || "By date";
  document.getElementById("sort-menu-arrow").textContent = sortDir === "asc" ? "↑" : "↓";

  document.querySelectorAll(".msg-col-btn[data-col-sort]").forEach((btn) => {
    const field = btn.dataset.colSort;
    const isSorted = field === sortField;
    btn.classList.toggle("sorted", isSorted);
    const ind = btn.querySelector(".col-sort-ind");
    if (ind) ind.textContent = isSorted ? (sortDir === "asc" ? "↑" : "↓") : "";
  });

  document.getElementById("rib-group-date").classList.toggle("active-toggle", groupByDate);
  document.getElementById("rib-density-grid").classList.toggle("active-toggle", listDensity === "grid");
  document.getElementById("rib-density-compact").classList.toggle("active-toggle", listDensity === "compact");
  elColHeader.classList.toggle("hidden", listDensity !== "grid");
  elMsgList.classList.toggle("compact-mode", listDensity === "compact");
}

function syncFilterTabsUI() {
  document.getElementById("filter-tab-all").classList.toggle("active", listFilter === "all");
  document.getElementById("filter-tab-unread").classList.toggle("active", listFilter === "unread");
}

function setSort(field) {
  if (sortField === field) {
    sortDir = sortDir === "desc" ? "asc" : "desc";
  } else {
    sortField = field;
    sortDir = field === "date" || field === "size" || field === "unread" || field === "flagged" ? "desc" : "asc";
  }
  localStorage.setItem("oo.sortField", sortField);
  localStorage.setItem("oo.sortDir", sortDir);
  syncSortUI();
  renderMessageList();
}

// Filtering, sorting, date groups, list dates and "In Folder" text are computed in Rust
// (oo-domain message_view, Tauri command arrange_message_list). The last result is cached here.
let arrangedRows = []; // activeMessages rows that are shown, in display order
let arrangedMeta = new Map(); // row object -> { date_text, location }
let arrangeSeq = 0;

function getFilteredAndSortedMessages() {
  return arrangedRows;
}

function toListRow(r, i) {
  return {
    i,
    received: Number(r.received) || 0,
    sent: Number(r.sent) || 0,
    sender: r.sender || "",
    subject: r.subject || "",
    size: Number(r.size) || 0,
    is_read: typeof r.is_read === "boolean" ? r.is_read : null,
    flags: Number(r.flags) || 0,
    flag_status: Number(r.flag_status) || 0,
    store_name: r.store_name || getStoreById(r._store_id || r.store_id)?.display_name || "",
    folder_path: String(r.folder_path || ""),
  };
}

async function arrangeActiveMessages() {
  const source = activeMessages;
  let arranged;
  try {
    arranged = await invoke("arrange_message_list", {
      rows: source.map(toListRow),
      opts: { sort_field: sortField, sort_dir: sortDir, filter: listFilter, group_by_date: groupByDate },
    });
  } catch (err) {
    log(`Arranging the message list failed: ${err}`, "err");
    arranged = { items: source.map((_, i) => ({ i, date_text: "", location: "" })), groups: [] };
  }
  return { source, arranged };
}

// ==================== POINTER-EVENT DRAG: MESSAGES ONTO FOLDERS (LEFT + RIGHT DRAG) ====================
let dragState = null;
let folderDragState = null;
let suppressNextContextMenuUntil = 0;
let suppressNextFolderClickUntil = 0;

async function executeMessageTransfer(srcStoreId, destStoreId, nids, destFolderNid, destName, isCopy) {
  if (!nids || nids.length === 0 || !srcStoreId || !destStoreId || !Number.isFinite(destFolderNid)) return;
  if (!isCopy && destStoreId === srcStoreId && destFolderNid === activeFolderNid) return;

  const removedActive = !isCopy && nids.includes(activeMsgNid) && srcStoreId === activeMsgStoreId;
  const neighbor = removedActive ? computeNeighborAfterRemoval(nids, srcStoreId) : null;
  const verb = isCopy ? "Copying" : "Moving";
  setStatus(`${verb} ${nids.length} message${nids.length === 1 ? "" : "s"} to ${destName || "folder"}…`);

  try {
    const res = await invoke("transfer_messages", {
      srcStoreId,
      destStoreId,
      msgNids: nids,
      destFolderNid,
      isCopy: Boolean(isCopy),
    });
    log(res.message, res.ok ? "ok" : "warn");
    setStatus(res.message);
    if (res.ok) {
      if (!isCopy) checkedNids.clear();
      await refreshStoresAndMessages();
      if (removedActive) {
        await selectNeighborOrClear(neighbor);
      }
    }
  } catch (err) {
    log(`${isCopy ? "Copy" : "Move"} failed: ${err}`, "err");
    setStatus(`${isCopy ? "Copy" : "Move"} failed: ${err}`);
  }
}

function cancelActiveDrag() {
  if (!dragState) return;
  if (dragState.ghost) dragState.ghost.remove();
  if (dragState.sourceEl) dragState.sourceEl.classList.remove("dragging-source");
  if (dragState.hoveredFolderEl) dragState.hoveredFolderEl.classList.remove("drop-target");
  window.removeEventListener("pointermove", onDragMove);
  window.removeEventListener("pointerup", onDragUp);
  window.removeEventListener("pointercancel", onDragCancel);
  document.removeEventListener("selectstart", blockTextSelectionWhileDragging);
  dragState = null;
}

function blockTextSelectionWhileDragging(e) {
  if (dragState || storeDragState || folderDragState) e.preventDefault();
}

function updateDragGhostLabel(e) {
  if (!dragState || !dragState.ghost) return;
  const count = dragState.nids.length;
  const action = dragState.rightDrag ? "Move/Copy" : e.ctrlKey ? "Copy" : "Move";
  dragState.ghost.textContent =
    count > 1 ? `${action} ${count} messages` : `${action}: ${dragState.subject}`;
}

function onDragMove(e) {
  if (!dragState) return;
  const dx = e.clientX - dragState.startX;
  const dy = e.clientY - dragState.startY;

  if (!dragState.active) {
    if (Math.hypot(dx, dy) < 6) return;
    dragState.active = true;
    window.getSelection()?.removeAllRanges();
    dragState.sourceEl.classList.add("dragging-source");
    const ghost = document.createElement("div");
    ghost.className = "drag-ghost";
    document.body.appendChild(ghost);
    dragState.ghost = ghost;
  }

  updateDragGhostLabel(e);
  dragState.ghost.style.left = `${e.clientX + 14}px`;
  dragState.ghost.style.top = `${e.clientY + 12}px`;

  const elUnder = document.elementFromPoint(e.clientX, e.clientY);
  const folderEl = elUnder ? elUnder.closest(".folder-row") : null;
  if (dragState.hoveredFolderEl && dragState.hoveredFolderEl !== folderEl) {
    dragState.hoveredFolderEl.classList.remove("drop-target");
  }
  dragState.hoveredFolderEl = folderEl;
  if (folderEl) folderEl.classList.add("drop-target");
}

async function onDragUp(e) {
  if (!dragState) return;
  const { active, rightDrag, srcStoreId, nids, hoveredFolderEl } = dragState;
  cancelActiveDrag();
  if (!active) return;

  suppressNextRowClickUntil = Date.now() + 250;
  if (rightDrag) {
    // Suppress the OS/browser trailing contextmenu event after a right-drag
    suppressNextContextMenuUntil = Date.now() + 350;
  }
  if (!hoveredFolderEl) return;

  const destStoreId = hoveredFolderEl.dataset.storeId || srcStoreId;
  const destNid = Number(hoveredFolderEl.dataset.folderNid);
  const destName = hoveredFolderEl.dataset.folderName || "";
  if (!Number.isFinite(destNid)) return;

  if (rightDrag) {
    const sameFolder = destStoreId === srcStoreId && destNid === activeFolderNid;
    const srcStore = getStoreById(srcStoreId);
    const dstStore = getStoreById(destStoreId);
    const canCopy = Boolean(dstStore?.writable);
    const canMove = Boolean(dstStore?.writable) && Boolean(srcStore?.writable) && !sameFolder;
    openContextMenuAt(e.clientX, e.clientY, [
      {
        label: `Move Here (${destName})`,
        disabled: !canMove,
        onClick: () => executeMessageTransfer(srcStoreId, destStoreId, nids, destNid, destName, false),
      },
      {
        label: `Copy Here (${destName})`,
        disabled: !canCopy,
        onClick: () => executeMessageTransfer(srcStoreId, destStoreId, nids, destNid, destName, true),
      },
      { sep: true },
      { label: "Cancel", onClick: () => {} },
    ]);
    return;
  }

  const isCopy = Boolean(e.ctrlKey);
  if (!isCopy && destStoreId === srcStoreId && destNid === activeFolderNid) return;
  await executeMessageTransfer(srcStoreId, destStoreId, nids, destNid, destName, isCopy);
}

function onDragCancel() {
  cancelActiveDrag();
}

// ==================== MULTI-SELECT: CTRL+CLICK, SHIFT+CLICK & SHIFT+DRAG ====================
function getVisibleOrderedRowNids() {
  return Array.from(elMsgList.querySelectorAll(".msg-row"))
    .map((el) => Number(el.dataset.msgNid))
    .filter((n) => Number.isFinite(n));
}

function syncSelectionVisuals() {
  const rowEls = Array.from(elMsgList.querySelectorAll(".msg-row"));
  let checkedVisible = 0;
  for (const el of rowEls) {
    const nid = Number(el.dataset.msgNid);
    const isChecked = checkedNids.has(nid);
    if (isChecked) checkedVisible++;
    el.classList.toggle("checked-row", isChecked);
    const cb = el.querySelector(".row-check");
    if (cb) cb.checked = isChecked;
  }
  elMsgList.classList.toggle("has-checked", checkedNids.size > 0);
  elChkSelectAll.checked = rowEls.length > 0 && checkedVisible === rowEls.length;
  elChkSelectAll.indeterminate = checkedVisible > 0 && checkedVisible < rowEls.length;
  elStatusItems.textContent =
    checkedNids.size > 1
      ? `Items: ${rowEls.length} · ${checkedNids.size} selected`
      : `Items: ${rowEls.length}`;
}

function selectRangeBetween(anchorNid, targetNid, additive = false, baseSet = null) {
  const ordered = getVisibleOrderedRowNids();
  if (ordered.length === 0) return;
  const idxA = ordered.indexOf(anchorNid);
  const idxB = ordered.indexOf(targetNid);
  if (idxB < 0) return;
  const start = idxA >= 0 ? Math.min(idxA, idxB) : idxB;
  const end = idxA >= 0 ? Math.max(idxA, idxB) : idxB;

  if (!additive) {
    checkedNids.clear();
    if (spamHitNids.size > 0) {
      spamHitNids.clear();
      spamHitReasons.clear();
      updateSpamInfoBar();
    }
  } else if (baseSet) {
    checkedNids.clear();
    for (const n of baseSet) checkedNids.add(n);
  }
  for (let i = start; i <= end; i++) {
    checkedNids.add(ordered[i]);
  }
  syncSelectionVisuals();
}

function findRowNidAtClientY(clientY) {
  const rowEls = Array.from(elMsgList.querySelectorAll(".msg-row"));
  if (rowEls.length === 0) return null;
  for (const el of rowEls) {
    const r = el.getBoundingClientRect();
    if (clientY >= r.top && clientY <= r.bottom) {
      const nid = Number(el.dataset.msgNid);
      return Number.isFinite(nid) ? nid : null;
    }
  }
  const firstRect = rowEls[0].getBoundingClientRect();
  if (clientY < firstRect.top) return Number(rowEls[0].dataset.msgNid);
  return Number(rowEls[rowEls.length - 1].dataset.msgNid);
}

function stopShiftRangeDrag() {
  if (!shiftDragState) return;
  if (shiftDragState.scrollTimer) clearInterval(shiftDragState.scrollTimer);
  document.body.classList.remove("row-dragging");
  document.removeEventListener("selectstart", blockTextSelectionWhileDragging);
  window.removeEventListener("pointermove", onShiftDragMove);
  window.removeEventListener("pointerup", onShiftDragEnd);
  window.removeEventListener("pointercancel", onShiftDragEnd);
  shiftDragState = null;
}

function updateShiftDragAtY(clientY) {
  if (!shiftDragState) return;
  const nid = findRowNidAtClientY(clientY);
  if (nid === null || nid === shiftDragState.lastTargetNid) return;
  shiftDragState.lastTargetNid = nid;
  selectRangeBetween(
    shiftDragState.anchorNid,
    nid,
    shiftDragState.additive,
    shiftDragState.baseSet
  );
}

function onShiftDragMove(e) {
  if (!shiftDragState) return;
  shiftDragState.lastClientY = e.clientY;
  window.getSelection()?.removeAllRanges();
  updateShiftDragAtY(e.clientY);

  // Smooth auto-scroll when dragging near top or bottom of message list
  const rect = elMsgList.getBoundingClientRect();
  const edge = 28;
  const delta =
    e.clientY < rect.top + edge
      ? -18
      : e.clientY > rect.bottom - edge
        ? 18
        : 0;
  if (delta !== 0 && !shiftDragState.scrollTimer) {
    shiftDragState.scrollTimer = setInterval(() => {
      if (!shiftDragState) return;
      const r = elMsgList.getBoundingClientRect();
      const d =
        shiftDragState.lastClientY < r.top + edge
          ? -18
          : shiftDragState.lastClientY > r.bottom - edge
            ? 18
            : 0;
      if (d === 0) {
        clearInterval(shiftDragState.scrollTimer);
        shiftDragState.scrollTimer = null;
        return;
      }
      elMsgList.scrollTop += d;
      updateShiftDragAtY(shiftDragState.lastClientY);
    }, 35);
  }
}

function onShiftDragEnd() {
  if (!shiftDragState) return;
  suppressNextRowClickUntil = Date.now() + 250;
  stopShiftRangeDrag();
}

function beginShiftRangeDrag(e, row) {
  e.preventDefault();
  cancelActiveDrag();
  stopShiftRangeDrag();
  window.getSelection()?.removeAllRanges();

  const ordered = getVisibleOrderedRowNids();
  const candidateAnchor =
    selectionAnchorNid !== null && ordered.includes(selectionAnchorNid)
      ? selectionAnchorNid
      : activeMsgNid !== null && ordered.includes(activeMsgNid)
        ? activeMsgNid
        : row.nid;
  selectionAnchorNid = candidateAnchor;

  const additive = Boolean(e.ctrlKey || e.metaKey);
  const baseSet = additive ? new Set(checkedNids) : null;
  selectRangeBetween(candidateAnchor, row.nid, additive, baseSet);

  shiftDragState = {
    anchorNid: candidateAnchor,
    lastTargetNid: row.nid,
    lastClientY: e.clientY,
    additive,
    baseSet,
    scrollTimer: null,
  };
  document.body.classList.add("row-dragging");
  document.addEventListener("selectstart", blockTextSelectionWhileDragging);
  window.addEventListener("pointermove", onShiftDragMove);
  window.addEventListener("pointerup", onShiftDragEnd);
  window.addEventListener("pointercancel", onShiftDragEnd);
}

function handleRowClick(e, row, rowStoreId) {
  if (Date.now() < suppressNextRowClickUntil) return;

  if (e.shiftKey) {
    e.preventDefault();
    window.getSelection()?.removeAllRanges();
    const ordered = getVisibleOrderedRowNids();
    const anchor =
      selectionAnchorNid !== null && ordered.includes(selectionAnchorNid)
        ? selectionAnchorNid
        : activeMsgNid !== null && ordered.includes(activeMsgNid)
          ? activeMsgNid
          : row.nid;
    selectionAnchorNid = anchor;
    selectRangeBetween(anchor, row.nid, Boolean(e.ctrlKey || e.metaKey));
    return;
  }

  if (e.ctrlKey || e.metaKey) {
    e.preventDefault();
    window.getSelection()?.removeAllRanges();
    // If transitioning from a single active email to multi-select, include the first email too!
    if (
      checkedNids.size === 0 &&
      activeMsgNid !== null &&
      activeMsgNid !== row.nid &&
      activeMsgStoreId === rowStoreId
    ) {
      checkedNids.add(activeMsgNid);
    }
    if (checkedNids.has(row.nid)) {
      checkedNids.delete(row.nid);
      if (spamHitNids.has(row.nid)) {
        spamHitNids.delete(row.nid);
        spamHitReasons.delete(row.nid);
        updateSpamInfoBar();
      }
    } else {
      checkedNids.add(row.nid);
    }
    selectionAnchorNid = row.nid;
    syncSelectionVisuals();
    return;
  }

  // Plain click: clear normal multi-selection (keep explicit spam-banner ticks if active)
  if (checkedNids.size > 0) {
    if (spamHitNids.size === 0) {
      checkedNids.clear();
    } else {
      for (const n of Array.from(checkedNids)) {
        if (!spamHitNids.has(n)) checkedNids.delete(n);
      }
    }
    syncSelectionVisuals();
  }
  selectionAnchorNid = row.nid;
  openMessage(rowStoreId, row.nid, false);
}

function beginPointerDrag(e, row, rowEl) {
  if (e.button !== 0 && e.button !== 2) return;
  if (e.target && e.target.closest("input[type='checkbox']")) return;
  if (e.button === 0 && e.shiftKey) {
    beginShiftRangeDrag(e, row);
    return;
  }
  cancelActiveDrag();
  const srcStoreId = row._store_id || activeStoreId;
  const nids = checkedNids.has(row.nid) && checkedNids.size > 1 ? Array.from(checkedNids) : [row.nid];
  dragState = {
    srcStoreId,
    nids,
    subject: row.subject || "(No subject)",
    sourceEl: rowEl,
    rightDrag: e.button === 2,
    startX: e.clientX,
    startY: e.clientY,
    active: false,
    ghost: null,
    hoveredFolderEl: null,
  };
  document.addEventListener("selectstart", blockTextSelectionWhileDragging);
  window.addEventListener("pointermove", onDragMove);
  window.addEventListener("pointerup", onDragUp);
  window.addEventListener("pointercancel", onDragCancel);
}

// ==================== POINTER-EVENT DRAG: REORDER CHILD FOLDERS ====================
function clearFolderDropIndicators() {
  elFolderTree.querySelectorAll(".folder-row").forEach((el) => {
    el.classList.remove("drop-before", "drop-after");
  });
}

function cancelFolderReorderDrag() {
  if (!folderDragState) return;
  if (folderDragState.ghost) folderDragState.ghost.remove();
  if (folderDragState.sourceEl) folderDragState.sourceEl.classList.remove("dragging-folder");
  clearFolderDropIndicators();
  window.removeEventListener("pointermove", onFolderDragMove);
  window.removeEventListener("pointerup", onFolderDragUp);
  window.removeEventListener("pointercancel", onFolderDragCancel);
  document.removeEventListener("selectstart", blockTextSelectionWhileDragging);
  folderDragState = null;
}

function onFolderDragMove(e) {
  if (!folderDragState) return;
  const dx = e.clientX - folderDragState.startX;
  const dy = e.clientY - folderDragState.startY;
  if (!folderDragState.active) {
    if (Math.hypot(dx, dy) < 6) return;
    folderDragState.active = true;
    window.getSelection()?.removeAllRanges();
    folderDragState.sourceEl.classList.add("dragging-folder");
    const ghost = document.createElement("div");
    ghost.className = "drag-ghost";
    ghost.textContent = `Reorder folder: ${folderDragState.folderName}`;
    document.body.appendChild(ghost);
    folderDragState.ghost = ghost;
  }

  folderDragState.ghost.style.left = `${e.clientX + 14}px`;
  folderDragState.ghost.style.top = `${e.clientY + 12}px`;

  clearFolderDropIndicators();
  const siblings = Array.from(
    elFolderTree.querySelectorAll(
      `.folder-row[data-parent-key="${CSS.escape(folderDragState.parentKey)}"]`
    )
  );
  let targetEl = null;
  let position = "after";
  for (const s of siblings) {
    const rect = s.getBoundingClientRect();
    const midY = rect.top + rect.height / 2;
    if (e.clientY < midY) {
      targetEl = s;
      position = "before";
      break;
    }
    targetEl = s;
    position = "after";
  }
  folderDragState.targetChildKey = targetEl ? targetEl.dataset.childKey : null;
  folderDragState.position = position;
  if (targetEl && targetEl.dataset.childKey !== folderDragState.childKey) {
    targetEl.classList.add(position === "before" ? "drop-before" : "drop-after");
  }
}

async function onFolderDragUp() {
  if (!folderDragState) return;
  const { active, parentKey, childKey, targetChildKey, position } = folderDragState;
  cancelFolderReorderDrag();
  if (!active || !targetChildKey || targetChildKey === childKey) return;

  suppressNextFolderClickUntil = Date.now() + 250;

  const siblings = Array.from(
    elFolderTree.querySelectorAll(`.folder-row[data-parent-key="${CSS.escape(parentKey)}"]`)
  ).map((el) => el.dataset.childKey);
  const filtered = siblings.filter((k) => k !== childKey);
  const idx = filtered.indexOf(targetChildKey);
  if (idx < 0) return;
  const insertAt = position === "before" ? idx : idx + 1;
  filtered.splice(insertAt, 0, childKey);

  try {
    await invoke("reorder_child_folders", {
      parentKey,
      childKeys: filtered,
    });
    await refreshMountedStores(false); // re-reads the stores, now sorted with the new order, and redraws the tree
    setStatus("Updated folder order.");
  } catch (err) {
    log(`Folder reorder failed: ${err}`, "err");
  }
}

function onFolderDragCancel() {
  cancelFolderReorderDrag();
}

function beginFolderReorderDrag(e, storeId, f, rowEl) {
  if (e.button !== 0) return;
  cancelFolderReorderDrag();
  folderDragState = {
    storeId,
    parentKey: f.parentKey,
    childKey: f.childKey,
    folderName: f.name,
    sourceEl: rowEl,
    startX: e.clientX,
    startY: e.clientY,
    active: false,
    ghost: null,
    targetChildKey: null,
    position: "after",
  };
  document.addEventListener("selectstart", blockTextSelectionWhileDragging);
  window.addEventListener("pointermove", onFolderDragMove);
  window.addEventListener("pointerup", onFolderDragUp);
  window.addEventListener("pointercancel", onFolderDragCancel);
}

// ==================== POINTER-EVENT DRAG: REORDER MAILBOXES / PSTs IN TREE ====================
let storeDragState = null;

function clearStoreDropIndicators() {
  elFolderTree.querySelectorAll(".store-root-row").forEach((el) => {
    el.classList.remove("drop-before", "drop-after");
  });
}

function cancelStoreReorderDrag() {
  if (!storeDragState) return;
  if (storeDragState.ghost) storeDragState.ghost.remove();
  if (storeDragState.sourceEl) storeDragState.sourceEl.classList.remove("dragging-store");
  clearStoreDropIndicators();
  window.removeEventListener("pointermove", onStoreDragMove);
  window.removeEventListener("pointerup", onStoreDragUp);
  window.removeEventListener("pointercancel", onStoreDragCancel);
  document.removeEventListener("selectstart", blockTextSelectionWhileDragging);
  storeDragState = null;
}

function onStoreDragMove(e) {
  if (!storeDragState) return;
  const dx = e.clientX - storeDragState.startX;
  const dy = e.clientY - storeDragState.startY;
  if (!storeDragState.active) {
    if (Math.hypot(dx, dy) < 6) return;
    storeDragState.active = true;
    window.getSelection()?.removeAllRanges();
    storeDragState.sourceEl.classList.add("dragging-store");
    const ghost = document.createElement("div");
    ghost.className = "drag-ghost";
    ghost.textContent = `Reorder: ${storeDragState.displayName}`;
    document.body.appendChild(ghost);
    storeDragState.ghost = ghost;
  }

  storeDragState.ghost.style.left = `${e.clientX + 14}px`;
  storeDragState.ghost.style.top = `${e.clientY + 12}px`;

  clearStoreDropIndicators();
  const roots = Array.from(elFolderTree.querySelectorAll(".store-root-row"));
  let targetEl = null;
  let position = "after";
  for (const r of roots) {
    const rect = r.getBoundingClientRect();
    const midY = rect.top + rect.height / 2;
    if (e.clientY < midY) {
      targetEl = r;
      position = "before";
      break;
    }
    targetEl = r;
    position = "after";
  }
  storeDragState.targetStoreId = targetEl ? targetEl.dataset.storeId : null;
  storeDragState.position = position;
  if (targetEl && targetEl.dataset.storeId !== storeDragState.storeId) {
    targetEl.classList.add(position === "before" ? "drop-before" : "drop-after");
  }
}

async function onStoreDragUp() {
  if (!storeDragState) return;
  const { active, storeId, targetStoreId, position } = storeDragState;
  cancelStoreReorderDrag();
  if (!active || !targetStoreId || targetStoreId === storeId) return;

  // Suppress the trailing click event so dragging doesn't collapse the mailbox!
  suppressNextRootClickUntil = Date.now() + 250;

  const ids = mountedStores.map((s) => s.store_id).filter((id) => id !== storeId);
  const idx = ids.indexOf(targetStoreId);
  if (idx < 0) return;
  const insertAt = position === "before" ? idx : idx + 1;
  ids.splice(insertAt, 0, storeId);

  try {
    mountedStores = await invoke("reorder_stores", { storeIds: ids });
    renderFolderTree();
    setStatus("Updated mailbox order.");
  } catch (err) {
    log(`Reorder failed: ${err}`, "err");
  }
}

function onStoreDragCancel() {
  cancelStoreReorderDrag();
}

let suppressNextRootClickUntil = 0;

function beginStoreReorderDrag(e, store, rootEl) {
  if (e.button !== 0) return;
  if (e.target && e.target.closest(".store-detach-btn, .chevron")) return;
  cancelStoreReorderDrag();
  storeDragState = {
    storeId: store.store_id,
    displayName: store.display_name,
    sourceEl: rootEl,
    startX: e.clientX,
    startY: e.clientY,
    active: false,
    ghost: null,
    targetStoreId: null,
    position: "after",
  };
  document.addEventListener("selectstart", blockTextSelectionWhileDragging);
  window.addEventListener("pointermove", onStoreDragMove);
  window.addEventListener("pointerup", onStoreDragUp);
  window.addEventListener("pointercancel", onStoreDragCancel);
}

// ==================== MULTI-STORE FOLDER TREE ====================
// The backend returns each store's folders already in folder-pane order (saved drag order, then
// well-known folders at the top level, then by name: oo-domain message_view::folder_sibling_cmp).
function flattenFolders(nodes, depth = 0, out = [], storeId = "", parentNid = 0) {
  const parentKey = `${storeId}|${parentNid}`;
  for (const n of nodes || []) {
    const childKey = String(n.info?.nid);
    const hasChildren = !!(n.children && n.children.length > 0);
    out.push({ ...n.info, depth, parentKey, childKey, hasChildren });
    if (hasChildren) {
      flattenFolders(n.children, depth + 1, out, storeId, n.info?.nid || 0);
    }
  }
  return out;
}

function findFolderInStore(store, nameLower) {
  if (!store) return null;
  const flat = flattenFolders(store.folders);
  return flat.find((f) => (f.name || "").toLowerCase() === nameLower) || null;
}

function renderFolderTree() {
  elFolderTree.innerHTML = "";

  if (mountedStores.length === 0) {
    elFolderTree.innerHTML = `
      <div class="empty-state">
        <p>No mailbox loaded yet.</p>
        <div style="display:flex;flex-direction:column;gap:6px;margin-top:8px;">
          <button id="btn-empty-sample-dyn" class="btn btn-primary">Open Sample Mailbox</button>
          <button id="btn-empty-file-dyn" class="btn">Add Account / Open PST…</button>
        </div>
      </div>`;
    document.getElementById("btn-empty-sample-dyn")?.addEventListener("click", openSamplePst);
    document.getElementById("btn-empty-file-dyn")?.addEventListener("click", () => openBackstage("accounts"));
    return;
  }

  for (const store of mountedStores) {
    const isCollapsed = collapsedStores.has(store.store_id);
    const isActiveStore = store.store_id === activeStoreId;

    const isRootSelected = isActiveStore && activeFolderNid === null;
    const rootRow = document.createElement("div");
    rootRow.className =
      "store-root-row" +
      (isActiveStore ? " active-store" : "") +
      (isRootSelected ? " selected-root" : "");
    rootRow.dataset.storeId = store.store_id;
    rootRow.title = `${store.display_name} — click to select; click arrow to expand/collapse`;

    const toggleCollapseStore = () => {
      if (collapsedStores.has(store.store_id)) {
        collapsedStores.delete(store.store_id);
      } else {
        collapsedStores.add(store.store_id);
      }
      saveCollapsedStores();
      renderFolderTree();
    };

    const chev = document.createElement("span");
    chev.className = "chevron tree-arrow" + (isCollapsed ? " collapsed" : "");
    chev.title = isCollapsed ? "Expand mailbox folders" : "Collapse mailbox folders";
    chev.addEventListener("click", (e) => {
      e.stopPropagation();
      toggleCollapseStore();
    });
    rootRow.appendChild(chev);

    const labelEl = document.createElement("span");
    labelEl.className = "folder-name";
    labelEl.textContent = store.display_name;
    rootRow.appendChild(labelEl);

    if (store.kind === "pst") {
      const badge = document.createElement("span");
      badge.className = "store-root-badge";
      badge.textContent = "PST";
      rootRow.appendChild(badge);
    } else if (store.kind === "sample") {
      const badge = document.createElement("span");
      badge.className = "store-root-badge";
      badge.textContent = "Sample";
      rootRow.appendChild(badge);
    }

    if (store.kind === "pst" || store.kind === "sample") {
      const btnClose = document.createElement("button");
      btnClose.type = "button";
      btnClose.className = "store-detach-btn";
      btnClose.title = `Close '${store.display_name}' from folder tree (file kept on disk)`;
      btnClose.textContent = "✕";
      btnClose.addEventListener("click", async (e) => {
        e.stopPropagation();
        try {
          const msg = await invoke("detach_store", { storeId: store.store_id });
          log(msg, "ok");
          if (activeStoreId === store.store_id) {
            activeStoreId = null;
            activeFolderNid = null;
            activeMessages = [];
            clearReadingPane();
          }
          await refreshMountedStores(true);
        } catch (err) {
          log(`Close PST failed: ${err}`, "err");
        }
      });
      rootRow.appendChild(btnClose);
    }

    rootRow.addEventListener("pointerdown", (e) => beginStoreReorderDrag(e, store, rootRow));
    rootRow.addEventListener("click", async () => {
      if (Date.now() < suppressNextRootClickUntil) return;
      // Clicking the mailbox / PST name selects the top-level root (so Folder -> New Folder
      // creates a top-level folder inside this account/PST); clicking the arrow toggles collapse!
      activeStoreId = store.store_id;
      activeFolderNid = null;
      activeFolderName = store.display_name;
      activeMessages = [];
      checkedNids.clear();
      clearReadingPane();
      try {
        await invoke("set_active_store", { storeId: store.store_id });
      } catch (_) {}
      updateStoreMetadata();
      renderFolderTree();
      renderMessageList();
      if (elFolderTitle) elFolderTitle.textContent = store.display_name;
      setStatus(
        store.writable
          ? `Selected "${store.display_name}" — click Folder → New Folder (or right-click) to create a top-level folder.`
          : `Selected "${store.display_name}" (read-only — enable editing in Account Settings → Data Files to create folders).`
      );
    });
    rootRow.addEventListener("dblclick", (e) => {
      e.stopPropagation();
      toggleCollapseStore();
    });
    rootRow.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      e.stopPropagation();
      const items = [
        {
          label: collapsedStores.has(store.store_id) ? "Expand Mailbox" : "Collapse Mailbox",
          onClick: () => {
            if (collapsedStores.has(store.store_id)) collapsedStores.delete(store.store_id);
            else collapsedStores.add(store.store_id);
            saveCollapsedStores();
            renderFolderTree();
          },
        },
        {
          label: "Expand All Folders",
          onClick: () => {
            collapsedStores.delete(store.store_id);
            saveCollapsedStores();
            setAllFoldersCollapsed(store, false);
          },
        },
        {
          label: "Collapse All Folders",
          onClick: () => setAllFoldersCollapsed(store, true),
        },
      ];
      if (store.kind === "account" && store.account_id) {
        items.push({
          label: "Sync Account Now",
          onClick: () => triggerAccountSync(store.account_id),
        });
      }
      if (store.writable) {
        items.push({
          label: "New Top-Level Folder…",
          onClick: () => promptCreateFolder(store.store_id, null),
        });
      }
      items.push({ sep: true });
      items.push({
        label: "Verify PST Integrity",
        onClick: () => runVerifyPst(store.store_id),
      });
      if (store.kind === "pst" || store.kind === "sample") {
        items.push({ sep: true });
        items.push({
          label: `Close "${store.display_name}"`,
          danger: true,
          onClick: async () => {
            try {
              const msg = await invoke("detach_store", { storeId: store.store_id });
              log(msg, "ok");
              if (activeStoreId === store.store_id) {
                activeStoreId = null;
                activeFolderNid = null;
                activeMessages = [];
                clearReadingPane();
              }
              await refreshMountedStores(true);
            } catch (err) {
              log(`Close PST failed: ${err}`, "err");
            }
          },
        });
      }
      openContextMenuAt(e.clientX, e.clientY, items);
    });

    elFolderTree.appendChild(rootRow);

    if (!isCollapsed) {
      const flat = flattenFolders(store.folders, 0, [], store.store_id, store.ipm_root || 0);
      let hideBelowDepth = -1; // while >= 0, rows deeper than this belong to a collapsed folder
      for (const f of flat) {
        if (hideBelowDepth >= 0) {
          if (f.depth > hideBelowDepth) continue;
          hideBelowDepth = -1;
        }
        const folderCollapsed = f.hasChildren && collapsedFolders.has(`${store.store_id}|${f.nid}`);
        if (folderCollapsed) hideBelowDepth = f.depth;
        const row = document.createElement("div");
        const hasUnread = (f.unread_count || 0) > 0;
        const isActive = store.store_id === activeStoreId && f.nid === activeFolderNid;
        row.className =
          "folder-row" + (isActive ? " active" : "") + (hasUnread ? " has-unread" : "");
        row.style.paddingLeft = `${10 + f.depth * 14}px`;
        row.dataset.storeId = store.store_id;
        row.dataset.folderNid = String(f.nid);
        row.dataset.folderName = f.name;
        row.dataset.parentKey = f.parentKey;
        row.dataset.childKey = f.childKey;
        row.title = `${f.name} — drag to reorder sibling folders, or drop messages here`;

        // Expand / collapse arrow for folders with subfolders (a blank of the same width keeps names aligned).
        const fchev = document.createElement("span");
        fchev.className = "folder-chevron";
        if (f.hasChildren) {
          fchev.classList.add("tree-arrow");
          if (folderCollapsed) fchev.classList.add("collapsed");
          fchev.title = folderCollapsed ? "Expand subfolders" : "Collapse subfolders";
          fchev.addEventListener("pointerdown", (e) => e.stopPropagation());
          fchev.addEventListener("click", (e) => {
            e.stopPropagation();
            toggleFolderCollapsed(store.store_id, f.nid);
          });
        }
        row.appendChild(fchev);

        const nameEl = document.createElement("span");
        nameEl.className = "folder-name";
        nameEl.textContent = f.name;
        row.appendChild(nameEl);

        if (hasUnread) {
          const unreadEl = document.createElement("span");
          unreadEl.className = "folder-unread";
          unreadEl.textContent = String(f.unread_count);
          row.appendChild(unreadEl);
        }

        row.addEventListener("pointerdown", (e) => beginFolderReorderDrag(e, store.store_id, f, row));
        row.addEventListener("click", () => {
          if (Date.now() < suppressNextFolderClickUntil) return;
          selectFolder(store.store_id, f.nid, f.name);
        });
        if (f.hasChildren) {
          row.addEventListener("dblclick", (e) => {
            e.stopPropagation();
            toggleFolderCollapsed(store.store_id, f.nid);
          });
        }
        row.addEventListener("contextmenu", (e) => {
          e.preventDefault();
          e.stopPropagation();
          const lowerName = (f.name || "").toLowerCase();
          const isTrash = lowerName === "deleted items" || lowerName === "trash";
          const items = [];
          if (f.hasChildren) {
            items.push(
              {
                label: folderCollapsed ? "Expand Folder" : "Collapse Folder",
                onClick: () => toggleFolderCollapsed(store.store_id, f.nid),
              },
              { sep: true }
            );
          }
          items.push(
            {
              label: "New Subfolder…",
              disabled: !store.writable,
              onClick: () => promptCreateFolder(store.store_id, f.nid),
            },
            {
              label: "Rename Folder…",
              disabled: !store.writable,
              onClick: () => promptRenameFolder(store.store_id, f.nid, f.name),
            },
            {
              label: "Delete Folder",
              disabled: !store.writable,
              danger: true,
              onClick: () => confirmDeleteFolder(store.store_id, f.nid, f.name),
            },
            { sep: true },
            {
              label: "Mark All as Read",
              disabled: !store.writable,
              onClick: () => markFolderAllRead(store.store_id, f.nid),
            }
          );
          if (isTrash) {
            items.push({
              label: `Empty "${f.name}"…`,
              disabled: !store.writable,
              danger: true,
              onClick: () => confirmEmptyDeletedItems(store.store_id, f.nid, f.name),
            });
          }
          items.push({ sep: true });
          items.push({
            label: "Properties…",
            onClick: () => showFolderProperties(store.store_id, f.nid),
          });
          openContextMenuAt(e.clientX, e.clientY, items);
        });
        elFolderTree.appendChild(row);
      }
    }
  }
}

async function refreshMountedStores(autoSelectIfNone = false) {
  mountedStores = await invoke("list_mounted_stores");
  updateStoreMetadata();
  renderFolderTree();

  if (autoSelectIfNone && (!activeStoreId || activeFolderNid === null) && mountedStores.length > 0) {
    const firstStore = mountedStores[0];
    const inbox = findFolderInStore(firstStore, "inbox") || flattenFolders(firstStore.folders)[0];
    if (inbox) {
      await selectFolder(firstStore.store_id, inbox.nid, inbox.name);
    }
  }
}

function activeFolderJunkRole(name = activeFolderName) {
  const lower = (name || "").trim().toLowerCase();
  if (lower === "inbox") return "inbox";
  if (lower === "junk email" || lower === "spam") return "junk";
  return null;
}

async function maybeRunAutoSpamCheck(storeId, folderNid, folderName, force = false) {
  const role = activeFolderJunkRole(folderName);
  if (!role) return;
  const store = getStoreById(storeId);
  if (!store || store.kind !== "account") return;
  const cacheKey = `${storeId}:${folderNid}`;
  const now = Date.now();
  if (!force && now - (lastSpamCheckAt.get(cacheKey) || 0) < 30_000) {
    return;
  }
  lastSpamCheckAt.set(cacheKey, now);
  try {
    const res = await invoke("run_inbox_spam_check", {
      storeId,
      folderNid,
      folderRole: role,
      force,
    });
    // Ensure user hasn't navigated away while scan was running
    if (activeStoreId !== storeId || activeFolderNid !== folderNid) return;
    if (!res.enabled) return;
    // Remove previously auto-ticked spam hits from checkedNids before applying fresh results
    for (const prevNid of spamHitNids) {
      checkedNids.delete(prevNid);
    }
    spamHitNids.clear();
    spamHitReasons.clear();
    for (const hit of res.hits || []) {
      spamHitNids.add(hit.nid);
      spamHitReasons.set(hit.nid, hit.reason || "Matched Junk Cleaner rule");
      checkedNids.add(hit.nid);
    }
    updateSpamInfoBar();
    renderMessageList();
    if (force) {
      log(
        `Spam check (${folderName}): ${res.hits.length} flagged among newest ${res.scanned} message(s).`,
        res.hits.length > 0 ? "warn" : "ok"
      );
    }
  } catch (e) {
    if (force) log(`Spam check failed: ${e}`, "err");
  }
}

async function selectFolder(storeId, folderNid, folderName) {
  activeStoreId = storeId;
  activeFolderNid = folderNid;
  activeFolderName = folderName || "";
  activeSearchQuery = "";
  elSearchInput.value = "";
  elBtnSearchClear.classList.add("hidden");
  checkedNids.clear();
  spamHitNids.clear();
  spamHitReasons.clear();
  selectionAnchorNid = null;
  updateSpamInfoBar();
  updateStoreMetadata();
  renderFolderTree();

  invoke("set_active_store", { storeId }).catch(() => {});
  await loadFolderMessages(storeId, folderNid);
  maybeRunAutoSpamCheck(storeId, folderNid, folderName, false);
}

function updateLoadMoreBar() {
  if (!elLoadMoreBar) return;
  const store = getStoreById(activeStoreId);
  const show = Boolean(!activeSearchQuery && store && store.kind === "account" && activeFolderNid !== null);
  elLoadMoreBar.classList.toggle("hidden", !show);
}

async function loadFolderMessages(storeId, folderNid) {
  try {
    const rows = await invoke("get_messages", { storeId, folderNid });
    activeMessages = (rows || []).map((r) => ({ ...r, _store_id: storeId }));
    renderMessageList();
    updateLoadMoreBar();
    const store = getStoreById(storeId);
    setStatus(
      `Loaded ${activeMessages.length} item(s) in ${store ? store.display_name + " / " : ""}${activeFolderName || "folder"}.`
    );
  } catch (e) {
    log(`Failed loading messages: ${e}`, "err");
  }
}

async function refreshStoresAndMessages() {
  await refreshMountedStores(false);
  if (activeSearchQuery) {
    await runSearch();
  } else if (activeStoreId && activeFolderNid !== null) {
    await loadFolderMessages(activeStoreId, activeFolderNid);
  }
}

// ==================== MESSAGE LIST (CLASSIC OUTLOOK GROUPED TABLE) ====================
function updateSpamInfoBar() {
  const n = spamHitNids.size;
  if (n === 0) {
    elSpamBar.classList.add("hidden");
    return;
  }
  const role = activeFolderJunkRole();
  const btnPrimary = document.getElementById("btn-spam-primary");
  const btnBlockDel = document.getElementById("btn-spam-block-delete");
  if (role === "junk") {
    elSpamBarText.textContent =
      n === 1
        ? "1 junk message matches Junk Cleaner rules and is ticked. Untick to keep in Junk."
        : `${n} junk messages match Junk Cleaner rules and are ticked. Untick any to keep in Junk.`;
    if (btnPrimary) btnPrimary.textContent = "Not Junk (to Inbox)";
    if (btnBlockDel) btnBlockDel.classList.add("hidden");
  } else {
    elSpamBarText.textContent =
      n === 1
        ? "1 message looks like spam and is ticked. Untick if it is not spam."
        : `${n} messages look like spam and are ticked. Untick any that are not spam.`;
    if (btnPrimary) btnPrimary.textContent = "Move to Junk";
    if (btnBlockDel) btnBlockDel.classList.remove("hidden");
  }
  elSpamBar.classList.remove("hidden");
}

async function renderMessageList() {
  const seq = ++arrangeSeq;
  const { source, arranged } = await arrangeActiveMessages();
  if (seq !== arrangeSeq) return; // a newer render has started; let it draw
  arrangedRows = arranged.items.map((it) => source[it.i]);
  arrangedMeta = new Map(arranged.items.map((it) => [source[it.i], it]));

  const isSearchMode = Boolean(activeSearchQuery);
  elMsgList.innerHTML = "";
  elMsgList.classList.toggle("has-checked", checkedNids.size > 0);
  elMsgList.classList.toggle("search-mode", isSearchMode);
  elColHeader.classList.toggle("search-mode", isSearchMode);
  document.getElementById("col-hdr-folder")?.classList.toggle("hidden", !isSearchMode);
  const rows = arrangedRows;
  const checkedInRows = rows.filter((r) => checkedNids.has(r.nid)).length;
  elStatusItems.textContent =
    checkedNids.size > 1
      ? `Items: ${rows.length} · ${checkedNids.size} selected`
      : `Items: ${rows.length}`;
  elChkSelectAll.checked = rows.length > 0 && checkedInRows === rows.length;
  elChkSelectAll.indeterminate = checkedInRows > 0 && checkedInRows < rows.length;

  if (rows.length === 0) {
    elMsgList.innerHTML = `<div class="empty-state">${
      activeSearchQuery
        ? "No messages match your search."
        : listFilter === "unread"
          ? "No unread messages."
          : "This folder is empty."
    }</div>`;
    return;
  }

  if (arranged.groups.length > 0) {
    for (const g of arranged.groups) {
      const bucket = g.label;
      const items = rows.slice(g.start, g.start + g.count);
      const isCollapsed = collapsedGroups.has(bucket);
      const hdr = document.createElement("div");
      hdr.className = "date-group-hdr";
      hdr.innerHTML = `<span class="date-group-chevron">${isCollapsed ? "›" : "⌄"}</span><span>${bucket}</span><span class="date-group-count">(${items.length})</span>`;
      hdr.addEventListener("click", () => {
        if (collapsedGroups.has(bucket)) collapsedGroups.delete(bucket);
        else collapsedGroups.add(bucket);
        renderMessageList();
      });
      elMsgList.appendChild(hdr);

      if (!isCollapsed) {
        for (const r of items) {
          elMsgList.appendChild(buildMessageRowElement(r));
        }
      }
    }
  } else {
    for (const r of rows) {
      elMsgList.appendChild(buildMessageRowElement(r));
    }
  }
}

function buildMessageRowElement(row) {
  const isUnread = isRowUnread(row);
  const isFlagged = row.flag_status === 2;
  const isChecked = checkedNids.has(row.nid);
  const rowStoreId = row._store_id || activeStoreId;

  const isSpamHit = spamHitNids.has(row.nid);
  const el = document.createElement("div");
  el.className =
    "msg-row" +
    (isUnread ? " unread" : "") +
    (row.nid === activeMsgNid && rowStoreId === activeMsgStoreId ? " active" : "") +
    (isChecked ? " checked-row" : "") +
    (isSpamHit ? " spam-hit" : "");
  el.dataset.msgNid = String(row.nid);
  el.dataset.storeId = rowStoreId || "";
  if (isSpamHit && spamHitReasons.has(row.nid)) {
    el.title = spamHitReasons.get(row.nid);
  }

  const isSearchMode = Boolean(activeSearchQuery);
  const meta = arrangedMeta.get(row);
  const dateText = meta?.date_text || "";
  const searchLoc = isSearchMode ? meta?.location || "" : "";

  if (listDensity === "compact") {
    el.innerHTML = `
      <div class="compact-top">
        <span class="compact-sender"></span>
        <span class="compact-date"></span>
      </div>
      <div class="compact-sub"></div>
      ${searchLoc ? '<div class="compact-folder"></div>' : ""}
    `;
    el.querySelector(".compact-sender").textContent =
      (row.has_attachments ? "📎 " : "") + (isFlagged ? "⚑ " : "") + (row.sender || "(Unknown)");
    el.querySelector(".compact-date").textContent = dateText;
    el.querySelector(".compact-sub").textContent = row.subject || "(No subject)";
    if (searchLoc) {
      const cf = el.querySelector(".compact-folder");
      cf.textContent = searchLoc;
      cf.title = searchLoc;
    }
  } else {
    const colChk = document.createElement("div");
    colChk.className = "col-chk";
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.className = "row-check";
    cb.checked = isChecked;
    cb.addEventListener("click", (e) => e.stopPropagation());
    cb.addEventListener("change", () => {
      if (cb.checked) {
        checkedNids.add(row.nid);
      } else {
        checkedNids.delete(row.nid);
        if (spamHitNids.has(row.nid)) {
          spamHitNids.delete(row.nid);
          spamHitReasons.delete(row.nid);
          el.classList.remove("spam-hit");
          el.removeAttribute("title");
          const role = activeFolderJunkRole();
          if (role) {
            invoke("record_spam_check_exception", {
              storeId: rowStoreId,
              msgNid: row.nid,
              folderRole: role,
              isException: true,
            }).catch(() => {});
          }
        }
      }
      el.classList.toggle("checked-row", cb.checked);
      if (cb.checked) selectionAnchorNid = row.nid;
      syncSelectionVisuals();
      updateSpamInfoBar();
    });
    colChk.appendChild(cb);

    const colIcons = document.createElement("div");
    colIcons.className = "col-icons";
    colIcons.textContent = `${row.has_attachments ? "📎" : ""}${isFlagged ? "⚑" : ""}`;
    if (isFlagged) colIcons.style.color = "var(--danger)";

    const colFrom = document.createElement("div");
    colFrom.className = "col-from";
    colFrom.textContent = row.sender || "(Unknown sender)";

    const colSubject = document.createElement("div");
    colSubject.className = "col-subject";
    colSubject.textContent = row.subject || "(No subject)";

    const colDate = document.createElement("div");
    colDate.className = "col-date";
    colDate.textContent = dateText;

    const colSize = document.createElement("div");
    colSize.className = "col-size";
    colSize.textContent = formatBytes(row.size);

    el.appendChild(colChk);
    el.appendChild(colIcons);
    el.appendChild(colFrom);
    el.appendChild(colSubject);
    if (isSearchMode) {
      const colFolder = document.createElement("div");
      colFolder.className = "col-folder";
      colFolder.textContent = searchLoc;
      colFolder.title = searchLoc;
      el.appendChild(colFolder);
    }
    el.appendChild(colDate);
    el.appendChild(colSize);
  }

  el.addEventListener("pointerdown", (e) => beginPointerDrag(e, row, el));
  el.addEventListener("click", (e) => handleRowClick(e, row, rowStoreId));
  el.addEventListener("dblclick", () => {
    if (activeFolderName.toLowerCase() === "drafts") {
      openCompose({ storeId: rowStoreId, draftNid: row.nid });
    } else {
      openMessagePopout(rowStoreId, row.nid);
    }
  });
  el.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    e.stopPropagation();
    if (Date.now() < suppressNextContextMenuUntil) return;
    const targetNids =
      checkedNids.has(row.nid) && checkedNids.size > 1 ? Array.from(checkedNids) : [row.nid];
    const multi = targetNids.length > 1;
    const store = getStoreById(rowStoreId);
    const writable = Boolean(store?.writable);
    const rowUnread = isRowUnread(row);
    const rowFlagged = row.flag_status === 2;
    const senderAddr =
      row.nid === activeMsgNid && rowStoreId === activeMsgStoreId && activeRenderedMsg?.sender_email
        ? activeRenderedMsg.sender_email
        : row.sender || "";

    const items = [
      {
        label: "Open in New Window",
        disabled: multi,
        onClick: () => openMessagePopout(rowStoreId, row.nid),
      },
      { sep: true },
      {
        label: "Reply",
        disabled: multi,
        onClick: () => openCompose({ storeId: rowStoreId, mode: "reply", sourceNid: row.nid }),
      },
      {
        label: "Reply All",
        disabled: multi,
        onClick: () => openCompose({ storeId: rowStoreId, mode: "reply_all", sourceNid: row.nid }),
      },
      {
        label: "Forward",
        disabled: multi,
        onClick: () => openCompose({ storeId: rowStoreId, mode: "forward", sourceNid: row.nid }),
      },
      { sep: true },
      {
        label: rowUnread ? "Mark as Read" : "Mark as Unread",
        disabled: !writable,
        onClick: () => setReadStateFor(rowStoreId, targetNids, rowUnread),
      },
      {
        label: rowFlagged ? "Clear Flag" : "Flag for Follow Up",
        disabled: !writable,
        onClick: () => setFlagFor(rowStoreId, targetNids, rowFlagged ? 0 : 2),
      },
      { sep: true },
      {
        label: multi ? `Archive (${targetNids.length})` : "Archive",
        disabled: !writable,
        onClick: () => archiveMessagesFor(rowStoreId, targetNids),
      },
      {
        label: multi ? `Move (${targetNids.length}) to Folder…` : "Move to Folder…",
        disabled: !writable,
        onClick: () => openMoveCopyModal({ srcStoreId: rowStoreId, nids: targetNids, isCopy: false }),
      },
      {
        label: multi ? `Copy (${targetNids.length}) to Folder…` : "Copy to Folder…",
        onClick: () => openMoveCopyModal({ srcStoreId: rowStoreId, nids: targetNids, isCopy: true }),
      },
      {
        label: multi ? `Delete (${targetNids.length})` : "Delete",
        disabled: !writable,
        danger: true,
        onClick: () => deleteMessagesFor(rowStoreId, targetNids),
      },
      { sep: true },
      {
        label: "Junk: Block Sender (Move to Junk)",
        disabled: !writable,
        danger: true,
        onClick: () => performJunkAction(rowStoreId, targetNids, "block_sender"),
      },
      {
        label: "Junk: Never Block Sender",
        onClick: () => performJunkAction(rowStoreId, targetNids, "never_block_sender"),
      },
      {
        label: "Junk: Never Block Sender's Domain",
        onClick: () => performJunkAction(rowStoreId, targetNids, "never_block_domain"),
      },
      {
        label: "Junk: Never Block Group / Mailing List",
        onClick: () => performJunkAction(rowStoreId, targetNids, "never_block_list"),
      },
      {
        label: "Junk: Not Junk (Move to Inbox)…",
        disabled: !writable,
        onClick: () => performNotJunkAction(rowStoreId, targetNids),
      },
      {
        label: "Junk: Junk E-mail Options…",
        onClick: () => openJunkOptionsModal(),
      },
      { sep: true },
      {
        label: "Export as EML…",
        disabled: multi,
        onClick: () => exportMessageAsEml(rowStoreId, row.nid, row.subject),
      },
      {
        label: "Message Properties…",
        disabled: multi,
        onClick: () => showMessageProperties(rowStoreId, row.nid),
      },
    ];
    openContextMenuAt(e.clientX, e.clientY, items);
  });
  return el;
}

// ==================== READING PANE ====================
function clearReadingPane() {
  activeMsgNid = null;
  activeMsgStoreId = null;
  activeRenderedMsg = null;
  shownMsgNid = null;
  shownMsgStoreId = null;
  readSeq++; // a read still in flight must not repaint the cleared pane
  elReaderUtility.classList.add("hidden");
  elReaderHeader.classList.add("hidden");
  elReaderFrame.classList.add("hidden");
  elReaderPlainText.classList.add("hidden");
  elReaderPlaceholder.classList.remove("hidden");
}

function updateReadingBodyMode() {
  if (!activeRenderedMsg) return;
  elBtnPlainText.classList.toggle("active", showPlainText);
  elBtnPlainText.textContent = showPlainText ? "HTML view" : "Plain text";
  if (showPlainText) {
    elReaderFrame.classList.add("hidden");
    elReaderPlainText.textContent = activeRenderedMsg.plain_text || "(No plain-text content)";
    elReaderPlainText.classList.remove("hidden");
  } else {
    elReaderPlainText.classList.add("hidden");
    elReaderFrame.srcdoc = activeRenderedMsg.safe_html;
    elReaderFrame.classList.remove("hidden");
  }
}

async function openMessage(storeId, msgNid, loadExternal) {
  const sid = storeId || activeStoreId;
  // "Previous" is the message that was shown, so rows skipped while arrowing
  // quickly past them are not marked read on selection change.
  const prevSid = shownMsgStoreId;
  const prevNid = shownMsgNid;
  const rpOpts = cachedAppSettings?.options || {};

  // Cancel any pending mark-as-read timer from the previous message
  if (markReadTimer) {
    clearTimeout(markReadTimer);
    markReadTimer = null;
  }

  // Honor "Mark item as read when selection changes" for the previous message
  if (
    rpOpts.read_pane_mark_on_selection_change &&
    prevNid !== null &&
    (prevNid !== msgNid || prevSid !== sid)
  ) {
    const prevStore = getStoreById(prevSid);
    const prevRow = activeMessages.find(
      (r) => r.nid === prevNid && (r._store_id || activeStoreId) === prevSid
    );
    if (prevRow && isRowUnread(prevRow) && prevStore?.writable) {
      prevRow.is_read = true;
      prevRow.flags |= 0x01;
      const prevEl = elMsgList.querySelector(`.msg-row[data-msg-nid="${prevNid}"]`);
      if (prevEl) prevEl.classList.remove("unread");
      invoke("set_message_state", { storeId: prevSid, msgNids: [prevNid], read: true, flag: null })
        .then(() => refreshMountedStores(false))
        .catch(() => {});
    }
  }

  activeMsgNid = msgNid;
  activeMsgStoreId = sid;
  document.querySelectorAll(".msg-row").forEach((el) => {
    el.classList.toggle("active", Number(el.dataset.msgNid) === msgNid && el.dataset.storeId === (sid || ""));
  });

  const seq = ++readSeq;
  // Wait for a read already running; if the user selected another message in
  // the meantime, this request is stale and is dropped without being read.
  while (readInFlight) {
    await readInFlight.catch(() => {});
    if (seq !== readSeq) return;
  }

  try {
    const pending = invoke("read_message", { storeId: sid, msgNid, loadExternal });
    readInFlight = pending;
    let msg;
    try {
      msg = await pending;
    } finally {
      if (readInFlight === pending) readInFlight = null;
    }
    if (seq !== readSeq) return; // superseded while reading: show the newer one
    activeRenderedMsg = msg;
    shownMsgNid = msgNid;
    shownMsgStoreId = sid;

    elReaderPlaceholder.classList.add("hidden");
    elReaderUtility.classList.remove("hidden");
    elReaderHeader.classList.remove("hidden");

    elHdrSubject.textContent = msg.subject || "(No subject)";
    const fromDisplay = msg.sender_name || msg.sender_email || "(Unknown)";
    elHdrFrom.textContent =
      msg.sender_email && msg.sender_name && msg.sender_name !== msg.sender_email
        ? `${msg.sender_name} <${msg.sender_email}>`
        : fromDisplay;
    elHdrAvatar.textContent = initialsFrom(msg.sender_name, msg.sender_email);
    elHdrAvatar.style.background = avatarColor(msg.sender_email || msg.sender_name || "?");
    elHdrTo.textContent = msg.to || "(Undisclosed recipients)";
    const hdrFolderEl = document.getElementById("hdr-folder-line");
    if (hdrFolderEl) {
      const matchedRow = activeSearchQuery
        ? activeMessages.find((r) => r.nid === msgNid && (r._store_id || activeStoreId) === sid)
        : null;
      const loc = matchedRow ? arrangedMeta.get(matchedRow)?.location || "" : "";
      if (loc) {
        hdrFolderEl.textContent = `In: ${loc}`;
        hdrFolderEl.classList.remove("hidden");
      } else {
        hdrFolderEl.textContent = "";
        hdrFolderEl.classList.add("hidden");
      }
    }
    elHdrDate.textContent = formatReaderDate(msg.received_iso || msg.sent_iso || "");

    const isDraft = activeFolderName.toLowerCase() === "drafts";
    elBtnEditDraft.classList.toggle("hidden", !isDraft);

    const visibleAtts = (msg.attachments || []).filter((a) => !a.hidden);
    if (visibleAtts.length > 0) {
      elHdrAtts.innerHTML = "";
      for (const att of visibleAtts) {
        const chip = document.createElement("button");
        chip.type = "button";
        chip.className = "att-chip";
        chip.title = `${att.filename} — click to Save As or Open`;
        const sizeTxt = att.size > 0 ? ` (${formatBytes(att.size)})` : "";
        chip.textContent = `📎 ${att.filename}${sizeTxt} ▾`;
        chip.addEventListener("click", (e) => {
          e.stopPropagation();
          openPopupMenu(chip, [
            { label: "Save As…", onClick: () => saveAttachmentAs(sid, msgNid, att) },
            { label: "Open with Default App", onClick: () => openAttachmentFile(sid, msgNid, att) },
          ]);
        });
        elHdrAtts.appendChild(chip);
      }
      elHdrAtts.classList.remove("hidden");
    } else {
      elHdrAtts.classList.add("hidden");
    }

    const phish = document.getElementById("phish-bar");
    document.getElementById("phish-text").textContent = msg.stats?.phishing_warning || "";
    phish.classList.toggle("hidden", !msg.stats?.phishing_warning);

    const blockedCount = msg.stats?.remote_images_blocked || 0;
    if (blockedCount > 0 && !msg.remote_loaded) {
      elTrustText.textContent = `To help protect your privacy, ${blockedCount} external image(s) were blocked.`;
      elTrustBanner.classList.remove("hidden");
    } else {
      elTrustBanner.classList.add("hidden");
    }

    if (msg.junk_verdict && msg.junk_verdict.is_junk) {
      elJunkSummary.textContent = `This message matched junk filters (score ${msg.junk_verdict.score}): ${msg.junk_verdict.reason}`;
      elJunkBar.classList.remove("hidden");
    } else {
      elJunkBar.classList.add("hidden");
    }

    updateReadingBodyMode();

    const imgs = (msg.stats?.inline_images_resolved || 0) + (msg.stats?.remote_images_loaded || 0);
    if (imgs > 0) {
      setStatus(`Showing ${imgs} message image${imgs === 1 ? "" : "s"}.`);
    } else {
      setStatus(msg.subject || "Ready");
    }

    const store = getStoreById(sid);
    const row = activeMessages.find((r) => r.nid === msgNid && (r._store_id || activeStoreId) === sid);
    const markOnView = rpOpts.read_pane_mark_on_view !== false;
    const waitSecs = Number.isFinite(Number(rpOpts.read_pane_wait_seconds))
      ? Math.max(0, Number(rpOpts.read_pane_wait_seconds))
      : 2;
    if (markOnView && row && isRowUnread(row) && store?.writable) {
      const doMarkRead = () => {
        if (activeMsgNid !== msgNid || activeMsgStoreId !== sid) return;
        if (!isRowUnread(row)) return;
        row.is_read = true;
        row.flags |= 0x01;
        const rowEl = elMsgList.querySelector(`.msg-row[data-msg-nid="${msgNid}"]`);
        if (rowEl) rowEl.classList.remove("unread");
        invoke("set_message_state", { storeId: sid, msgNids: [msgNid], read: true, flag: null })
          .then(() => refreshMountedStores(false))
          .catch(() => {});
      };
      if (waitSecs === 0) {
        doMarkRead();
      } else {
        markReadTimer = setTimeout(() => {
          markReadTimer = null;
          doMarkRead();
        }, waitSecs * 1000);
      }
    }
  } catch (e) {
    if (seq === readSeq) log(`Failed reading message: ${e}`, "err");
  }
}

// ==================== MESSAGE ACTIONS ====================
function computeNeighborAfterRemoval(removedNids, storeId) {
  const removed = new Set(removedNids);
  const rows = getFilteredAndSortedMessages();
  let anchorIdx = rows.findIndex(
    (r) => r.nid === activeMsgNid && (r._store_id || activeStoreId) === storeId
  );
  if (anchorIdx < 0) {
    anchorIdx = rows.findIndex(
      (r) => removed.has(r.nid) && (r._store_id || activeStoreId) === storeId
    );
  }
  if (anchorIdx < 0) return null;
  for (let i = anchorIdx + 1; i < rows.length; i++) {
    const r = rows[i];
    if (!removed.has(r.nid) || (r._store_id || activeStoreId) !== storeId) {
      return { storeId: r._store_id || activeStoreId, nid: r.nid };
    }
  }
  for (let i = anchorIdx - 1; i >= 0; i--) {
    const r = rows[i];
    if (!removed.has(r.nid) || (r._store_id || activeStoreId) !== storeId) {
      return { storeId: r._store_id || activeStoreId, nid: r.nid };
    }
  }
  return null;
}

async function selectNeighborOrClear(neighbor) {
  if (
    neighbor &&
    activeMessages.some(
      (r) => r.nid === neighbor.nid && (r._store_id || activeStoreId) === neighbor.storeId
    )
  ) {
    await openMessage(neighbor.storeId, neighbor.nid, false);
  } else {
    clearReadingPane();
  }
}

async function openMessagePopout(storeId, msgNid) {
  const sid = storeId || getEffectiveTargetStoreId();
  if (!sid || msgNid === null || msgNid === undefined) return;
  try {
    await invoke("open_message_window", { storeId: sid, msgNid });
  } catch (e) {
    log(`Failed opening message window: ${e}`, "err");
  }
}

async function saveAttachmentAs(storeId, msgNid, att) {
  try {
    const dest = await dialog.save({
      title: `Save Attachment — ${att.filename}`,
      defaultPath: att.filename || "attachment.bin",
    });
    if (!dest) return;
    const msg = await invoke("save_attachment", {
      storeId,
      msgNid,
      attIndex: att.index,
      destPath: String(dest),
    });
    log(msg, "ok");
  } catch (e) {
    log(`Save attachment failed: ${e}`, "err");
  }
}

async function openAttachmentFile(storeId, msgNid, att) {
  try {
    const msg = await invoke("open_attachment", {
      storeId,
      msgNid,
      attIndex: att.index,
    });
    log(msg, "ok");
  } catch (e) {
    log(`Open attachment failed: ${e}`, "err");
  }
}

async function exportMessageAsEml(storeId, msgNid, subject) {
  const sid = storeId || getEffectiveTargetStoreId();
  if (!sid || msgNid === null || msgNid === undefined) {
    log("Select a message first to export as EML.", "warn");
    return;
  }
  try {
    const safeBase = (subject || "message")
      .replace(/[\\/:*?"<>|]/g, "_")
      .trim()
      .slice(0, 80) || "message";
    const dest = await dialog.save({
      title: "Export Message as EML",
      defaultPath: `${safeBase}.eml`,
      filters: [{ name: "Email Message (*.eml)", extensions: ["eml"] }],
    });
    if (!dest) return;
    const msg = await invoke("export_message_eml", {
      storeId: sid,
      msgNid,
      destPath: String(dest),
    });
    log(msg, "ok");
  } catch (e) {
    log(`Export EML failed: ${e}`, "err");
  }
}

const elPropsModal = document.getElementById("props-modal");
const elPropsTitle = document.getElementById("props-title");
const elPropsTableBody = document.querySelector("#props-table tbody");
const elPropsHeadersWrap = document.getElementById("props-headers-wrap");
const elPropsHeaders = document.getElementById("props-headers");

function closePropsModal() {
  if (elPropsModal) elPropsModal.classList.add("hidden");
}

function renderPropsRows(rows) {
  elPropsTableBody.innerHTML = "";
  for (const [label, value] of rows) {
    const tr = document.createElement("tr");
    const td1 = document.createElement("td");
    td1.textContent = label;
    const td2 = document.createElement("td");
    td2.textContent = value || "—";
    tr.appendChild(td1);
    tr.appendChild(td2);
    elPropsTableBody.appendChild(tr);
  }
}

async function showMessageProperties(storeId, msgNid) {
  const sid = storeId || getEffectiveTargetStoreId();
  if (!sid || msgNid === null || msgNid === undefined) return;
  try {
    const p = await invoke("get_message_properties", { storeId: sid, msgNid });
    elPropsTitle.textContent = "Message Properties";
    const attNames = (p.attachments || [])
      .filter((a) => !a.hidden)
      .map((a) => `${a.filename} (${formatBytes(a.size)})`)
      .join(", ");
    const impMap = { 0: "Low", 1: "Normal", 2: "High" };
    renderPropsRows([
      ["Subject", p.subject || "(No subject)"],
      ["Mailbox", p.store_name],
      [
        "From",
        p.sender_email && p.sender_name && p.sender_name !== p.sender_email
          ? `${p.sender_name} <${p.sender_email}>`
          : p.sender_email || p.sender_name || "(Unknown)",
      ],
      ["To", p.to || "—"],
      ["Cc", p.cc || "—"],
      ["Received", p.received_iso ? formatReaderDate(p.received_iso) : "—"],
      ["Sent", p.sent_iso ? formatReaderDate(p.sent_iso) : "—"],
      ["Size", formatBytes(p.size) || `${p.size} B`],
      ["Importance", impMap[p.importance] || "Normal"],
      ["Message Class", p.message_class || "IPM.Note"],
      ["Internet ID", p.internet_message_id || "—"],
      ["Attachments", attNames || "None"],
      ["PST Node ID", `0x${p.nid.toString(16).toUpperCase()}`],
    ]);
    const hdrTitle = elPropsHeadersWrap.querySelector("strong");
    if (hdrTitle) hdrTitle.textContent = "Internet Headers";
    elPropsHeaders.textContent = p.raw_headers || "(No internet headers)";
    elPropsHeadersWrap.classList.remove("hidden");
    resetModalPosition(elPropsModal);
    elPropsModal.classList.remove("hidden");
  } catch (e) {
    log(`Failed loading message properties: ${e}`, "err");
  }
}

async function showFolderProperties(storeId, folderNid) {
  try {
    const p = await invoke("get_folder_properties", { storeId, folderNid });
    elPropsTitle.textContent = `Folder Properties — ${p.name}`;
    renderPropsRows([
      ["Folder Name", p.name],
      ["Mailbox", p.store_name],
      ["Store Type", p.store_kind],
      ["Access Mode", p.writable ? "Read / Write" : "Read-Only"],
      ["Total Items", String(p.content_count)],
      ["Unread Items", String(p.unread_count)],
      ["Has Subfolders", p.has_subfolders ? "Yes" : "No"],
      ["Estimated Size", formatBytes(p.total_bytes) || "0 B"],
      ["Folder NID", `0x${p.nid.toString(16).toUpperCase()}`],
    ]);
    elPropsHeadersWrap.classList.add("hidden");
    resetModalPosition(elPropsModal);
    elPropsModal.classList.remove("hidden");
  } catch (e) {
    log(`Failed loading folder properties: ${e}`, "err");
  }
}

async function openCompose(opts = {}) {
  try {
    await invoke("open_compose_window", {
      storeId: opts.storeId ?? getEffectiveTargetStoreId(),
      draftNid: opts.draftNid ?? null,
      mode: opts.mode ?? null,
      sourceNid: opts.sourceNid ?? null,
      toEmail: opts.toEmail ?? null,
    });
  } catch (e) {
    log(`Failed opening compose window: ${e}`, "err");
  }
}

async function deleteMessagesFor(sid, nids) {
  if (!nids || nids.length === 0 || !sid) return;
  const removedActive = nids.includes(activeMsgNid) && sid === activeMsgStoreId;
  const neighbor = removedActive ? computeNeighborAfterRemoval(nids, sid) : null;
  try {
    const res = await invoke("delete_messages", { storeId: sid, msgNids: nids, permanent: false });
    log(res.message, res.ok ? "ok" : "warn");
    if (res.ok) {
      checkedNids.clear();
      spamHitNids.clear();
      updateSpamInfoBar();
      await refreshStoresAndMessages();
      if (removedActive) {
        await selectNeighborOrClear(neighbor);
      }
    }
  } catch (e) {
    log(`Delete failed: ${e}`, "err");
  }
}

async function deleteSelectedMessages() {
  return deleteMessagesFor(getEffectiveTargetStoreId(), getEffectiveTargetNids());
}

async function archiveMessagesFor(sid, nids) {
  if (!nids || nids.length === 0 || !sid) return;
  const store = getStoreById(sid);
  const archiveFolder = findFolderInStore(store, "archive");
  if (!archiveFolder) {
    log("No Archive folder found in active mailbox.", "warn");
    return;
  }
  const removedActive = nids.includes(activeMsgNid) && sid === activeMsgStoreId;
  const neighbor = removedActive ? computeNeighborAfterRemoval(nids, sid) : null;
  try {
    const res = await invoke("move_messages", {
      storeId: sid,
      destStoreId: sid,
      msgNids: nids,
      destFolderNid: archiveFolder.nid,
    });
    log(`${res.message} → Archive`, res.ok ? "ok" : "warn");
    if (res.ok) {
      checkedNids.clear();
      await refreshStoresAndMessages();
      if (removedActive) {
        await selectNeighborOrClear(neighbor);
      }
    }
  } catch (e) {
    log(`Archive failed: ${e}`, "err");
  }
}

async function archiveSelectedMessages() {
  return archiveMessagesFor(getEffectiveTargetStoreId(), getEffectiveTargetNids());
}

async function setReadStateFor(sid, nids, markRead) {
  if (!nids || nids.length === 0 || !sid) return;
  try {
    const res = await invoke("set_message_state", {
      storeId: sid,
      msgNids: nids,
      read: markRead,
      flag: null,
    });
    log(res.message, res.ok ? "ok" : "warn");
    if (res.ok) await refreshStoresAndMessages();
  } catch (e) {
    log(`Toggle read state failed: ${e}`, "err");
  }
}

async function toggleUnreadSelected() {
  const nids = getEffectiveTargetNids();
  const sid = getEffectiveTargetStoreId();
  if (nids.length === 0 || !sid) return;
  const firstRow = activeMessages.find((r) => r.nid === nids[0]);
  const currentlyUnread = firstRow ? isRowUnread(firstRow) : false;
  return setReadStateFor(sid, nids, currentlyUnread);
}

async function setFlagFor(sid, nids, flagVal) {
  if (!nids || nids.length === 0 || !sid) return;
  try {
    const res = await invoke("set_message_state", {
      storeId: sid,
      msgNids: nids,
      read: null,
      flag: flagVal,
    });
    log(res.message, res.ok ? "ok" : "warn");
    if (res.ok) await refreshStoresAndMessages();
  } catch (e) {
    log(`Flag update failed: ${e}`, "err");
  }
}

async function setFlagSelected(flagVal) {
  return setFlagFor(getEffectiveTargetStoreId(), getEffectiveTargetNids(), flagVal);
}

async function performJunkAction(sid, nids, action, alsoTrust = false) {
  if (!sid || !nids || nids.length === 0) {
    log("Select a message first.", "warn");
    return;
  }
  const movesItem = action === "block_sender" || action === "not_junk";
  const removedActive = movesItem && nids.includes(activeMsgNid) && sid === activeMsgStoreId;
  const neighbor = removedActive ? computeNeighborAfterRemoval(nids, sid) : null;
  try {
    const res = await invoke("junk_action_message", {
      storeId: sid,
      msgNids: nids,
      action,
      alsoTrust,
    });
    log(res.message, res.ok ? "ok" : "warn");
    if (res.ok) {
      if (movesItem) {
        checkedNids.clear();
        spamHitNids.clear();
        spamHitReasons.clear();
        updateSpamInfoBar();
      }
      await refreshStoresAndMessages();
      if (removedActive) {
        await selectNeighborOrClear(neighbor);
      } else if (!movesItem) {
        if (activeMsgNid !== null) {
          await openMessage(activeMsgStoreId, activeMsgNid, false);
        }
        await maybeRunAutoSpamCheck(activeStoreId, activeFolderNid, activeFolderName, true);
      }
    }
  } catch (e) {
    log(`Junk action failed: ${e}`, "err");
  }
}

async function performNotJunkAction(sid, nids) {
  if (!sid || !nids || nids.length === 0) return;
  const alsoTrust = window.confirm(
    "Move selected message(s) to Inbox?\n\nClick OK to ALSO add the sender to Safe Senders, or Cancel to move without modifying Safe Senders."
  );
  await performJunkAction(sid, nids, "not_junk", alsoTrust);
}

async function runJunkScan() {
  if (!activeStoreId || activeFolderNid === null) return;
  setStatus("Scanning folder with 19-rule Hotmail Junk Cleaner…");
  try {
    const res = await invoke("scan_folder_junk", {
      storeId: activeStoreId,
      folderNid: activeFolderNid,
      moveFlagged: false,
    });
    for (const prevNid of spamHitNids) {
      checkedNids.delete(prevNid);
    }
    spamHitNids.clear();
    spamHitReasons.clear();
    for (const hit of res.hits || []) {
      spamHitNids.add(hit.nid);
      const summary = hit.verdict?.summary || "Flagged as junk";
      spamHitReasons.set(hit.nid, summary);
      checkedNids.add(hit.nid);
    }
    updateSpamInfoBar();
    renderMessageList();
    if (res.flagged === 0) {
      log(`Junk scan complete: 0 spam messages found among ${res.scanned} item(s).`, "ok");
    } else {
      log(`Junk scan flagged ${res.flagged} of ${res.scanned} message(s) and ticked them for review.`, "warn");
    }
  } catch (e) {
    log(`Junk scan failed: ${e}`, "err");
  }
}

async function markSenderAddress(kind, email) {
  if (!email) {
    log("Select a message first to mark its sender.", "warn");
    return;
  }
  try {
    const cmd = kind === "safe" ? "mark_sender_safe" : "mark_sender_blocked";
    const msg = await invoke(cmd, { email });
    log(msg, "ok");
    if (activeMsgNid !== null) await openMessage(activeMsgStoreId, activeMsgNid, false);
    await maybeRunAutoSpamCheck(activeStoreId, activeFolderNid, activeFolderName, true);
  } catch (e) {
    log(`Update sender list failed: ${e}`, "err");
  }
}

async function markCurrentSender(kind) {
  return markSenderAddress(kind, activeRenderedMsg?.sender_email);
}

async function runSearch() {
  const query = elSearchInput.value.trim();
  if (!query) {
    activeSearchQuery = "";
    elBtnSearchClear.classList.add("hidden");
    if (activeStoreId && activeFolderNid !== null) await loadFolderMessages(activeStoreId, activeFolderNid);
    updateLoadMoreBar();
    return;
  }
  const scope = elSearchScope.value;
  activeSearchQuery = query;
  elBtnSearchClear.classList.remove("hidden");
  updateLoadMoreBar();
  try {
    const hits = await invoke("search_messages", {
      query,
      storeId: scope === "folder" ? activeStoreId : null,
      folderNid: scope === "folder" ? activeFolderNid : null,
      searchBody: scope === "body",
      skipDeleted: false,
    });
    activeMessages = (hits || []).map((h) => ({
      ...h,
      _store_id: h.store_id,
    }));
    renderMessageList();
    setStatus(`Found ${activeMessages.length} message(s) matching "${query}".`);
  } catch (e) {
    log(`Search failed: ${e}`, "err");
  }
}

// ==================== STORES, ACCOUNTS & SYNC ====================
function updateStoreMetadata() {
  const active = getActiveStore();
  if (!active) {
    elBadgeStore.textContent = "No mailbox open";
    elStatusSync.textContent = "✓ Ready";
    return;
  }
  const mode = active.writable ? "Writable" : "Read-Only";
  elBadgeStore.textContent = `${mountedStores.length} open · Active: ${active.display_name} (${mode})`;
  const av = document.getElementById("btn-avatar-accounts");
  if (av) {
    const acct = connectedAccounts.find((a) => a.id === active.account_id) || connectedAccounts[0];
    av.textContent = acct ? initialsFrom(acct.display_name, acct.email) : "O";
    av.title = acct ? `${acct.email} — Click for Account Settings` : "Account Settings & Backstage";
  }
}

async function openSamplePst() {
  try {
    const summary = await invoke("create_sample_pst");
    collapsedStores.delete(summary.store_id);
    saveCollapsedStores();
    await refreshMountedStores(false);
    const store = getStoreById(summary.store_id);
    const inbox = findFolderInStore(store, "inbox") || flattenFolders(store?.folders)[0];
    if (inbox) await selectFolder(summary.store_id, inbox.nid, inbox.name);
    closeBackstage();
    log(`Added sample mailbox: ${summary.display_name}`, "ok");
  } catch (e) {
    log(`Failed opening sample PST: ${e}`, "err");
  }
}

async function openReadOnlyPst() {
  try {
    const picked = await dialog.open({
      multiple: false,
      title: "Add Outlook Data File (.pst / .ost) to Folder Tree — Read-Only",
      filters: [{ name: "Outlook Data Files", extensions: ["pst", "ost"] }],
    });
    if (!picked) return;
    const summary = await invoke("open_pst_readonly", { path: String(picked) });
    collapsedStores.delete(summary.store_id);
    saveCollapsedStores();
    await refreshMountedStores(false);
    const store = getStoreById(summary.store_id);
    const inbox = findFolderInStore(store, "inbox") || flattenFolders(store?.folders)[0];
    if (inbox) await selectFolder(summary.store_id, inbox.nid, inbox.name);
    closeBackstage();
    log(`Mounted PST (Read-Only) in folder tree: ${summary.display_name}`, "ok");
  } catch (e) {
    log(`Open PST failed: ${e}`, "err");
  }
}

async function triggerAccountSync(accountId) {
  const targets = accountId
    ? connectedAccounts.filter((a) => a.id === accountId)
    : connectedAccounts;
  if (targets.length === 0) {
    log("No cloud account connected yet. Sign in via File → Account Information.", "warn");
    return;
  }

  let totalNew = 0;
  let totalUpdated = 0;
  let hadErr = false;

  for (let i = 0; i < targets.length; i++) {
    const acct = targets[i];
    elStatusSync.textContent = `⟳ Syncing ${acct.email}…`;
    setStatus(`Syncing (${i + 1}/${targets.length}) ${acct.email}…`);
    try {
      const summary = await invoke("sync_account", { accountId: acct.id });
      totalNew += summary.imported || 0;
      totalUpdated += summary.updated || 0;
      log(summary.detail || `Synced ${summary.email}.`, "ok");
    } catch (e) {
      hadErr = true;
      log(`Sync failed for ${acct.email}: ${e}`, "err");
    }
    await refreshStoresAndMessages();
  }

  const nowTime = new Date().toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  elStatusSync.textContent = hadErr ? `⚠ Sync finished with warning · ${nowTime}` : `✓ Up to date · ${nowTime}`;
  setStatus(`Send/Receive complete (${targets.length} account(s): +${totalNew} new, ${totalUpdated} updated).`);
}

async function startOAuthSignIn(provider) {
  const hint = document.getElementById("signin-email-hint")?.value.trim() || null;
  setStatus(`Opening browser for ${provider} sign-in…`);
  try {
    const acct = await invoke("start_oauth_signin", { provider, emailHint: hint });
    log(`Signed in as ${acct.email} (${acct.provider}).`, "ok");
    await refreshAccountsView();
    const summary = await invoke("open_account_mirror", { accountId: acct.id });
    collapsedStores.delete(summary.store_id);
    saveCollapsedStores();
    await refreshMountedStores(false);
    const store = getStoreById(summary.store_id);
    const inbox = findFolderInStore(store, "inbox") || flattenFolders(store?.folders)[0];
    if (inbox) await selectFolder(summary.store_id, inbox.nid, inbox.name);
    closeBackstage();
    await triggerAccountSync(acct.id);
  } catch (e) {
    log(`${provider} sign-in failed: ${e}`, "err");
  }
}

async function refreshAccountsView() {
  try {
    const [accounts, oauthStatus, junkSummary, settings] = await Promise.all([
      invoke("list_accounts"),
      invoke("get_oauth_config_status"),
      invoke("get_junk_summary"),
      invoke("get_settings"),
    ]);
    connectedAccounts = accounts || [];
    if (settings) applyRuntimeOptions(settings);
    updateStoreMetadata();
    refreshBackstageInfoHeader();

    const msReady = Boolean(oauthStatus.microsoft_client_id);
    const ggReady = Boolean(oauthStatus.google_client_id);
    document.getElementById("oauth-config-status-text").textContent =
      `Microsoft OAuth: ${msReady ? "Configured ✓" : "Not set"} · Google OAuth: ${ggReady ? "Configured ✓" : "Not set"} (Override path: ${oauthStatus.config_path})`;
    document.getElementById("oauth-ms-client").value = oauthStatus.microsoft_client_id || "";
    document.getElementById("oauth-ms-tenant").value = oauthStatus.microsoft_tenant || "consumers";
    document.getElementById("oauth-google-client").value = oauthStatus.google_client_id || "";

    const listEl = document.getElementById("accounts-list");
    listEl.innerHTML = "";
    if (connectedAccounts.length === 0) {
      listEl.innerHTML = `<div class="empty-state" style="padding:12px;">No cloud accounts connected yet. Click <strong>Sign In with Microsoft</strong> or <strong>Sign In with Google</strong> above.</div>`;
    } else {
      for (const acct of connectedAccounts) {
        const card = document.createElement("div");
        card.className = "account-card";
        const meta = document.createElement("div");
        meta.className = "account-card-meta";
        const title = document.createElement("strong");
        title.textContent = `${acct.display_name || acct.email} (${acct.provider})`;
        const sub = document.createElement("span");
        sub.style.fontSize = "12px";
        sub.style.color = "var(--text-secondary)";
        sub.textContent = acct.email;
        meta.appendChild(title);
        meta.appendChild(sub);

        const acts = document.createElement("div");
        acts.className = "account-card-actions";
        const bOpen = document.createElement("button");
        bOpen.className = "btn btn-small";
        bOpen.textContent = "Go to Inbox";
        bOpen.addEventListener("click", async () => {
          const summary = await invoke("open_account_mirror", { accountId: acct.id });
          collapsedStores.delete(summary.store_id);
          saveCollapsedStores();
          await refreshMountedStores(false);
          const store = getStoreById(summary.store_id);
          const inbox = findFolderInStore(store, "inbox") || flattenFolders(store?.folders)[0];
          if (inbox) await selectFolder(summary.store_id, inbox.nid, inbox.name);
          closeBackstage();
        });
        const bSync = document.createElement("button");
        bSync.className = "btn btn-primary btn-small";
        bSync.textContent = "Sync Now";
        bSync.addEventListener("click", () => triggerAccountSync(acct.id));
        const bOut = document.createElement("button");
        bOut.className = "btn btn-danger btn-small";
        bOut.textContent = "Sign Out";
        bOut.addEventListener("click", async () => {
          const msg = await invoke("remove_account", { accountId: acct.id });
          log(msg, "warn");
          await refreshAccountsView();
          await refreshMountedStores(true);
        });
        acts.appendChild(bOpen);
        acts.appendChild(bSync);
        acts.appendChild(bOut);
        card.appendChild(meta);
        card.appendChild(acts);
        listEl.appendChild(card);
      }
    }

    const statsEl = document.getElementById("junk-stats-summary");
    statsEl.innerHTML = "";
    const pills = [
      `Safe senders/domains: ${junkSummary.safe_senders + junkSummary.safe_domains}`,
      `Blocked senders/domains: ${junkSummary.blocked_senders + junkSummary.blocked_domains}`,
      `Junk keywords: ${junkSummary.keywords_count} (threshold ${junkSummary.threshold})`,
      `Trust Center allowlist: ${(settings.trust_center?.trusted_senders?.length || 0) + (settings.trust_center?.trusted_domains?.length || 0)}`,
    ];
    for (const text of pills) {
      const sp = document.createElement("span");
      sp.className = "pill-badge";
      sp.textContent = text;
      statsEl.appendChild(sp);
    }
  } catch (e) {
    log(`Failed loading Account Information: ${e}`, "err");
  }
}

// ==================== CALENDAR, REMINDERS & PEOPLE BRIDGE ====================
let activeRemindersCache = [];

function updateRemindersBadge(list) {
  activeRemindersCache = Array.isArray(list) ? list : [];
  const count = activeRemindersCache.length;
  const btn = document.getElementById("status-reminders-btn");
  if (btn) {
    btn.classList.toggle("hidden", count === 0);
    btn.textContent = `🔔 ${count} Reminder${count === 1 ? "" : "s"}`;
  }
  const ribLbl = document.getElementById("rib-cal-rem-label");
  if (ribLbl) {
    ribLbl.textContent = count > 0 ? `Reminders (${count})` : "Reminders";
  }
}

document.getElementById("status-reminders-btn")?.addEventListener("click", () => {
  invoke("open_reminders_window").catch((e) => log(`Reminders window error: ${e}`, "err"));
});

window.OO = {
  invoke,
  listen,
  log,
  setStatus,
  getConnectedAccounts: () => connectedAccounts,
  getAppSettings: () => cachedAppSettings,
  openComposeTo: (email, accountId = null) =>
    openCompose({
      storeId: accountId ? `acct:${accountId}` : null,
      toEmail: email || "",
    }),
  switchMainView,
  resetModalPosition,
  updateRemindersBadge,
  setItemsStatus: (txt) => {
    if (elStatusItems) elStatusItems.textContent = txt;
  },
  openRemindersWindow: () => invoke("open_reminders_window"),
};

// ==================== EVENT WIRING ====================
document.getElementById("qat-sync").addEventListener("click", () => triggerAccountSync(null));
document.getElementById("qat-new").addEventListener("click", () => openCompose());
document.getElementById("qat-delete").addEventListener("click", deleteSelectedMessages);
document.getElementById("btn-search-go").addEventListener("click", runSearch);
elBtnSearchClear.addEventListener("click", () => {
  elSearchInput.value = "";
  runSearch();
});
elSearchInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") runSearch();
  if (e.key === "Escape") {
    elSearchInput.value = "";
    runSearch();
  }
});
document.getElementById("btn-theme-top").addEventListener("click", () => {
  applyTheme(uiTheme === "dark" ? "light" : "dark");
});
document.getElementById("btn-avatar-accounts").addEventListener("click", () => openBackstage("accounts"));

document.querySelectorAll(".rail-btn[data-view]").forEach((btn) => {
  btn.addEventListener("click", () => switchMainView(btn.dataset.view));
});
document.getElementById("rail-btn-file").addEventListener("click", () => openBackstage("accounts"));

document.getElementById("tab-file").addEventListener("click", () => openBackstage("accounts"));
document.querySelectorAll(".ribbon-tab[data-ribbon]").forEach((tab) => {
  tab.addEventListener("click", () => switchRibbonTab(tab.dataset.ribbon));
});
document.getElementById("btn-backstage-close").addEventListener("click", closeBackstage);
document.querySelectorAll(".backstage-nav-btn[data-bs]").forEach((btn) => {
  btn.addEventListener("click", () => switchBackstageSection(btn.dataset.bs));
});
document.getElementById("btn-backstage-exit")?.addEventListener("click", () => {
  invoke("exit_app").catch(() => window.close());
});

// Folder Pane header "+ PST" button
document.getElementById("btn-folders-add-pst").addEventListener("click", openReadOnlyPst);

// Ribbon HOME actions
document.getElementById("rib-new-email").addEventListener("click", () => openCompose());
document.getElementById("rib-new-items").addEventListener("click", (e) => {
  e.stopPropagation();
  openPopupMenu(e.currentTarget, [
    { label: "New Email Message", right: "Ctrl+N", onClick: () => openCompose() },
    { label: "New Folder…", onClick: () => promptCreateFolder(activeStoreId, null) },
    { sep: true },
    { label: "Add PST / OST File to Tree (Read-Only)…", onClick: openReadOnlyPst },
    { label: "Add Sample Test PST", onClick: openSamplePst },
  ]);
});
document.getElementById("rib-scan-junk").addEventListener("click", runJunkScan);
document.getElementById("rib-junk-menu")?.addEventListener("click", (e) => {
  e.stopPropagation();
  const nids = getEffectiveTargetNids();
  const sid = getEffectiveTargetStoreId();
  const hasMsg = nids.length > 0 && Boolean(sid);
  openPopupMenu(e.currentTarget, [
    {
      label: "Block Sender (Move to Junk)",
      disabled: !hasMsg,
      danger: true,
      onClick: () => performJunkAction(sid, nids, "block_sender"),
    },
    {
      label: "Never Block Sender",
      disabled: !hasMsg,
      onClick: () => performJunkAction(sid, nids, "never_block_sender"),
    },
    {
      label: "Never Block Sender's Domain",
      disabled: !hasMsg,
      onClick: () => performJunkAction(sid, nids, "never_block_domain"),
    },
    {
      label: "Never Block Group or Mailing List",
      disabled: !hasMsg,
      onClick: () => performJunkAction(sid, nids, "never_block_list"),
    },
    {
      label: "Not Junk (Move to Inbox)…",
      disabled: !hasMsg,
      onClick: () => performNotJunkAction(sid, nids),
    },
    { sep: true },
    {
      label: "Clean Junk Folder Now…",
      onClick: () => openCleanJunkModal(activeStoreId),
    },
    {
      label: "Junk E-mail Options…",
      onClick: () => openJunkOptionsModal(),
    },
    {
      label: "Junk Cleaner & 19 Rules Settings…",
      onClick: () => openAccountSettingsModal("junk"),
    },
  ]);
});
document.getElementById("rib-block-sender").addEventListener("click", () => {
  performJunkAction(getEffectiveTargetStoreId(), getEffectiveTargetNids(), "block_sender");
});
document.getElementById("rib-safe-sender").addEventListener("click", () => {
  performJunkAction(getEffectiveTargetStoreId(), getEffectiveTargetNids(), "never_block_sender");
});
document.getElementById("rib-delete").addEventListener("click", deleteSelectedMessages);
document.getElementById("rib-archive").addEventListener("click", archiveSelectedMessages);
document.getElementById("rib-reply").addEventListener("click", () => {
  if (activeMsgNid !== null) openCompose({ storeId: activeMsgStoreId, mode: "reply", sourceNid: activeMsgNid });
});
document.getElementById("rib-reply-all").addEventListener("click", () => {
  if (activeMsgNid !== null) openCompose({ storeId: activeMsgStoreId, mode: "reply_all", sourceNid: activeMsgNid });
});
document.getElementById("rib-forward").addEventListener("click", () => {
  if (activeMsgNid !== null) openCompose({ storeId: activeMsgStoreId, mode: "forward", sourceNid: activeMsgNid });
});
document.getElementById("rib-move").addEventListener("click", (e) => {
  e.stopPropagation();
  const nids = getEffectiveTargetNids();
  const srcSid = getEffectiveTargetStoreId();
  if (nids.length === 0 || !srcSid) return;
  const srcStore = getStoreById(srcSid);
  const items = [
    {
      label: "Other Folder… (Move Items)",
      right: "Ctrl+Shift+V",
      disabled: !srcStore?.writable,
      onClick: () => openMoveCopyModal({ srcStoreId: srcSid, nids, isCopy: false }),
    },
    {
      label: "Copy to Folder…",
      onClick: () => openMoveCopyModal({ srcStoreId: srcSid, nids, isCopy: true }),
    },
  ];
  for (const store of mountedStores) {
    if (!store.writable) continue;
    items.push({ sep: true });
    const flat = flattenFolders(store.folders, 0, [], store.store_id, store.ipm_root || 0);
    for (const f of flat.slice(0, 12)) {
      if (store.store_id === srcSid && f.nid === activeFolderNid) continue;
      items.push({
        label: `${store.display_name} / ${"  ".repeat(f.depth)}${f.name}`,
        disabled: !srcStore?.writable,
        onClick: () => executeMessageTransfer(srcSid, store.store_id, nids, f.nid, f.name, false),
      });
    }
  }
  if (items.length > 0) openPopupMenu(e.currentTarget, items);
});
document.getElementById("rib-rules").addEventListener("click", () => openBackstage("security"));
document.getElementById("rib-unread-read").addEventListener("click", toggleUnreadSelected);
document.getElementById("rib-flag").addEventListener("click", () => setFlagSelected(2));
document.getElementById("rib-clear-flag").addEventListener("click", () => setFlagSelected(0));
document.getElementById("rib-save-att")?.addEventListener("click", (e) => {
  e.stopPropagation();
  if (!activeRenderedMsg || activeMsgNid === null) {
    log("Select a message with attachments first.", "warn");
    return;
  }
  const visibleAtts = (activeRenderedMsg.attachments || []).filter((a) => !a.hidden);
  if (visibleAtts.length === 0) {
    log("The selected message has no attachments.", "warn");
    return;
  }
  if (visibleAtts.length === 1) {
    saveAttachmentAs(activeMsgStoreId, activeMsgNid, visibleAtts[0]);
    return;
  }
  openPopupMenu(
    e.currentTarget,
    visibleAtts.map((att) => ({
      label: `Save ${att.filename}`,
      right: formatBytes(att.size),
      onClick: () => saveAttachmentAs(activeMsgStoreId, activeMsgNid, att),
    }))
  );
});
document.getElementById("rib-export-eml")?.addEventListener("click", () => {
  exportMessageAsEml(activeMsgStoreId, activeMsgNid, activeRenderedMsg?.subject);
});
document.getElementById("rib-address-book").addEventListener("click", () => switchMainView("people"));
document.getElementById("rib-filter-unread").addEventListener("click", () => {
  listFilter = listFilter === "unread" ? "all" : "unread";
  syncFilterTabsUI();
  renderMessageList();
});

// Ribbon SEND / RECEIVE actions
document.getElementById("rib-sync-all").addEventListener("click", () => triggerAccountSync(null));
document.getElementById("rib-update-folder").addEventListener("click", refreshStoresAndMessages);
document.getElementById("rib-add-ms").addEventListener("click", () => startOAuthSignIn("microsoft"));
document.getElementById("rib-add-google").addEventListener("click", () => startOAuthSignIn("google"));
document.getElementById("rib-account-settings").addEventListener("click", () => openAccountSettingsModal("email"));

// Ribbon FOLDER actions
async function promptCreateFolder(storeId = null, parentNid = null) {
  const sid = storeId || activeStoreId;
  if (!sid) {
    log("Select a mailbox, PST, or folder first.", "warn");
    return;
  }
  const store = getStoreById(sid);
  if (store && !store.writable) {
    log(
      `"${store.display_name}" is read-only. Enable editing in Account Settings → Data Files → Settings first.`,
      "warn"
    );
    return;
  }
  const parentLabel = parentNid
    ? activeFolderName || "selected folder"
    : store?.display_name || "mailbox";
  const label = parentNid
    ? `New subfolder inside "${parentLabel}":`
    : `New top-level folder inside "${parentLabel}":`;
  const name = window.prompt(label);
  if (!name || !name.trim()) return;
  try {
    const res = await invoke("create_folder", {
      storeId: sid,
      parentNid,
      name: name.trim(),
    });
    log(res.message, res.ok ? "ok" : "warn");
    if (res.ok) {
      collapsedStores.delete(sid);
      saveCollapsedStores();
      await refreshMountedStores(false);
    }
  } catch (e) {
    log(`Create folder failed: ${e}`, "err");
  }
}

async function promptRenameFolder(storeId, folderNid, currentName) {
  const next = window.prompt("Rename folder to:", currentName || "");
  if (!next || !next.trim() || next.trim() === currentName) return;
  try {
    const res = await invoke("rename_folder", {
      storeId,
      folderNid,
      newName: next.trim(),
    });
    log(res.message, res.ok ? "ok" : "warn");
    if (res.ok) {
      if (storeId === activeStoreId && folderNid === activeFolderNid) {
        activeFolderName = next.trim();
      }
      await refreshMountedStores(false);
    }
  } catch (e) {
    log(`Rename folder failed: ${e}`, "err");
  }
}

async function confirmDeleteFolder(storeId, folderNid, folderName) {
  if (!window.confirm(`Delete folder "${folderName}"?`)) return;
  try {
    const res = await invoke("delete_folder", { storeId, folderNid });
    log(res.message, res.ok ? "ok" : "warn");
    if (res.ok) {
      if (storeId === activeStoreId && folderNid === activeFolderNid) {
        activeFolderNid = null;
        activeMessages = [];
        clearReadingPane();
      }
      await refreshMountedStores(true);
    }
  } catch (e) {
    log(`Delete folder failed: ${e}`, "err");
  }
}

async function markFolderAllRead(storeId, folderNid) {
  const sid = storeId || activeStoreId;
  const fnid = folderNid ?? activeFolderNid;
  if (!sid || fnid === null) return;
  try {
    const rows =
      sid === activeStoreId && fnid === activeFolderNid
        ? activeMessages
        : (await invoke("get_messages", { storeId: sid, folderNid: fnid })) || [];
    const unreadNids = rows.filter((r) => isRowUnread(r)).map((r) => r.nid);
    if (unreadNids.length === 0) {
      setStatus("No unread messages in folder.");
      return;
    }
    const res = await invoke("set_message_state", {
      storeId: sid,
      msgNids: unreadNids,
      read: true,
      flag: null,
    });
    log(res.message, res.ok ? "ok" : "warn");
    if (res.ok) await refreshStoresAndMessages();
  } catch (e) {
    log(`Mark all read failed: ${e}`, "err");
  }
}

async function confirmEmptyDeletedItems(storeId, folderNid, folderName) {
  if (
    !window.confirm(
      `Permanently delete ALL items in "${folderName}"?\n\nThis cannot be undone.`
    )
  ) {
    return;
  }
  setStatus(`Emptying "${folderName}"…`);
  try {
    const res = await invoke("empty_deleted_items", {
      storeId,
      folderNid,
      confirmed: true,
    });
    log(res.message, res.ok ? "ok" : "warn");
    if (res.ok) {
      if (storeId === activeStoreId && folderNid === activeFolderNid) {
        clearReadingPane();
      }
      await refreshStoresAndMessages();
    }
  } catch (e) {
    log(`Empty Deleted Items failed: ${e}`, "err");
  }
}

document.getElementById("rib-new-folder").addEventListener("click", () => promptCreateFolder(activeStoreId, activeFolderNid));
document.getElementById("rib-mark-all-read").addEventListener("click", () => markFolderAllRead(activeStoreId, activeFolderNid));
document.getElementById("rib-folder-scan-junk").addEventListener("click", runJunkScan);
document.getElementById("rib-open-pst").addEventListener("click", openReadOnlyPst);
document.getElementById("rib-sample-pst").addEventListener("click", openSamplePst);
async function runVerifyPst(storeId = null) {
  const sid = storeId || activeStoreId;
  const store = getStoreById(sid);
  setStatus(`Verifying PST integrity for ${store?.display_name || "active store"}…`);
  try {
    const rep = await invoke("check_pst_health", { storeId: sid });
    const chk = rep.check || {};
    const ver = rep.verify || {};
    const checkProblems = chk.problems ?? 0;
    const verifyBlocks = ver.blocks ?? 0;
    const verifyCrc = ver.crc_errors ?? 0;
    const verifyProblems = ver.problems ?? 0;
    const ok = checkProblems === 0 && verifyCrc === 0 && verifyProblems === 0;
    // The check counts stale FMap bytes as one problem; say how many bytes (Repair rewrites them).
    const fmapMatch = /(\d+) FMap bytes disagree/.exec(rep.check_text || "");
    const fmapNote = fmapMatch ? ` (${fmapMatch[1]} stale FMap bytes)` : "";
    log(
      `PST Integrity (${store?.display_name || "PST"}): Check problems=${checkProblems} | Verify blocks=${verifyBlocks}, CRC errors=${verifyCrc}, problems=${verifyProblems}`,
      ok ? "ok" : "warn"
    );

    if (elPropsModal) {
      elPropsTitle.textContent = `PST Integrity Report — ${store?.display_name || "PST"}`;
      renderPropsRows([
        ["Status", ok ? "✓ Healthy (0 problems found)" : `⚠ ${checkProblems + verifyCrc + verifyProblems} issue(s) detected${fmapNote}`],
        ["File", store?.path || "—"],
        ["Structure Check Problems", fmapMatch ? `${checkProblems}${fmapNote}, minor; Repair rewrites them` : String(checkProblems)],
        ["Verify Blocks Scanned", String(verifyBlocks)],
        ["Verify CRC Errors", String(verifyCrc)],
        ["Verify Structural Problems", String(verifyProblems)],
        [
          "Breakdown (Refs / NIDs / Tables / AMAP / Folders)",
          `${chk.refs_problems ?? 0} / ${chk.nids_problems ?? 0} / ${chk.tables_problems ?? 0} / ${chk.amap_problems ?? 0} / ${chk.folder_problems ?? 0}`,
        ],
      ]);
      const fullLog = [
        "=== opst_check ===",
        (rep.check_text || "").trim() || "(no issues reported)",
        "",
        "=== opst_verify ===",
        (rep.verify_text || "").trim() || "(no issues reported)",
      ].join("\n");
      const hdrTitle = elPropsHeadersWrap.querySelector("strong");
      if (hdrTitle) hdrTitle.textContent = "Check & Verify Details";
      elPropsHeaders.textContent = fullLog;
      elPropsHeadersWrap.classList.remove("hidden");
      resetModalPosition(elPropsModal);
    elPropsModal.classList.remove("hidden");
    }
  } catch (e) {
    log(`PST check failed: ${e}`, "err");
  }
}
document.getElementById("rib-verify-pst").addEventListener("click", () => runVerifyPst(activeStoreId));

// Ribbon VIEW actions
document.getElementById("rib-density-grid").addEventListener("click", () => {
  listDensity = "grid";
  localStorage.setItem("oo.density", listDensity);
  syncSortUI();
  renderMessageList();
});
document.getElementById("rib-density-compact").addEventListener("click", () => {
  listDensity = "compact";
  localStorage.setItem("oo.density", listDensity);
  syncSortUI();
  renderMessageList();
});
document.getElementById("rib-toggle-theme").addEventListener("click", () => {
  applyTheme(uiTheme === "dark" ? "light" : "dark");
});
document.querySelectorAll("[data-sort-pick]").forEach((btn) => {
  btn.addEventListener("click", () => setSort(btn.dataset.sortPick));
});
document.getElementById("rib-reverse-sort").addEventListener("click", () => {
  sortDir = sortDir === "desc" ? "asc" : "desc";
  localStorage.setItem("oo.sortDir", sortDir);
  syncSortUI();
  renderMessageList();
});
document.getElementById("rib-group-date").addEventListener("click", () => {
  groupByDate = !groupByDate;
  localStorage.setItem("oo.groupByDate", String(groupByDate));
  syncSortUI();
  renderMessageList();
});
function toggleFolderPane() {
  const pane = document.getElementById("pane-folders");
  const spl = document.getElementById("split-folders-list");
  const hidden = pane.classList.toggle("hidden");
  spl.classList.toggle("hidden", hidden);
  document.getElementById("rib-toggle-folders").classList.toggle("active-toggle", !hidden);
}
document.getElementById("rib-toggle-folders").addEventListener("click", toggleFolderPane);
document.getElementById("btn-folders-collapse").addEventListener("click", toggleFolderPane);
document.getElementById("rib-toggle-reader").addEventListener("click", (e) => {
  e.stopPropagation();
  const pane = document.getElementById("pane-reader");
  const spl = document.getElementById("split-list-reader");
  const isShown = !pane.classList.contains("hidden");
  openPopupMenu(e.currentTarget, [
    {
      label: isShown ? "✓ Right (Show)" : "Right (Show)",
      onClick: () => {
        pane.classList.remove("hidden");
        spl.classList.remove("hidden");
        document.getElementById("rib-toggle-reader").classList.add("active-toggle");
      },
    },
    {
      label: !isShown ? "✓ Off (Hide)" : "Off (Hide)",
      onClick: () => {
        pane.classList.add("hidden");
        spl.classList.add("hidden");
        document.getElementById("rib-toggle-reader").classList.remove("active-toggle");
      },
    },
    { sep: true },
    {
      label: "Options…",
      onClick: () => openReadingPaneOptionsModal(true),
    },
  ]);
});

// Ribbon HELP actions
const elAboutModal = document.getElementById("about-modal");
function openAboutModal() {
  const env = cachedEnvInfo;
  if (env) {
    document.getElementById("about-version-line").textContent = `Version ${env.app_version} (Rev ${env.build_revision})`;
    document.getElementById("about-ver").textContent = env.app_version;
    document.getElementById("about-rev").textContent = `Rev ${env.build_revision}`;
    document.getElementById("about-time").textContent = env.build_timestamp || "—";
    document.getElementById("about-openpst").textContent = `openpst-rs ${env.openpst_version} (Rust engine)`;
    document.getElementById("about-platform").textContent = `${env.os} / ${env.arch}`;
    document.getElementById("about-session").textContent = env.xdg_session_type
      ? `${env.xdg_session_type}${env.wayland_display ? ` (${env.wayland_display})` : ""}`
      : "native";
  }
  resetModalPosition(elAboutModal);
  elAboutModal.classList.remove("hidden");
}
function closeAboutModal() {
  elAboutModal.classList.add("hidden");
}
document.getElementById("rib-about").addEventListener("click", openAboutModal);
document.getElementById("btn-about-ok").addEventListener("click", closeAboutModal);
document.getElementById("btn-about-x").addEventListener("click", closeAboutModal);
elAboutModal.addEventListener("click", (e) => {
  if (e.target === elAboutModal) closeAboutModal();
});
document.getElementById("btn-about-copy").addEventListener("click", async () => {
  const env = cachedEnvInfo;
  if (!env) return;
  const text = `OpenOutlook v${env.app_version} (Rev ${env.build_revision}) | Built ${env.build_timestamp} | openpst-rs ${env.openpst_version} | ${env.os}/${env.arch} (${env.xdg_session_type || "native"})`;
  try {
    await navigator.clipboard.writeText(text);
    setStatus("Copied version info to clipboard.");
  } catch (_) {
    setStatus(text);
  }
});
document.getElementById("rib-open-diag").addEventListener("click", () => openBackstage("diagnostics"));
async function runSecretProbe() {
  try {
    const res = await invoke("probe_secret_store");
    log(`OS Secret Store (${res.backend}): ${res.detail}`, res.ok ? "ok" : "warn");
  } catch (e) {
    log(`Secret probe failed: ${e}`, "err");
  }
}
document.getElementById("rib-secret-probe").addEventListener("click", runSecretProbe);

// Message List Filter Tabs, Column Sort, Select-All, & Spam InfoBar
document.getElementById("filter-tab-all").addEventListener("click", () => {
  listFilter = "all";
  syncFilterTabsUI();
  renderMessageList();
});
document.getElementById("filter-tab-unread").addEventListener("click", () => {
  listFilter = "unread";
  syncFilterTabsUI();
  renderMessageList();
});
document.querySelectorAll(".msg-col-btn[data-col-sort]").forEach((btn) => {
  btn.addEventListener("click", () => setSort(btn.dataset.colSort));
});
document.getElementById("btn-sort-menu").addEventListener("click", (e) => {
  e.stopPropagation();
  const items = Object.entries(SORT_LABELS).map(([k, label]) => ({
    label,
    active: sortField === k,
    right: sortField === k ? (sortDir === "asc" ? "↑" : "↓") : "",
    onClick: () => setSort(k),
  }));
  items.push({ sep: true });
  items.push({
    label: groupByDate ? "✓ Show in Date Groups" : "Show in Date Groups",
    onClick: () => {
      groupByDate = !groupByDate;
      localStorage.setItem("oo.groupByDate", String(groupByDate));
      syncSortUI();
      renderMessageList();
    },
  });
  openPopupMenu(e.currentTarget, items);
});
elChkSelectAll.addEventListener("change", () => {
  const visible = getFilteredAndSortedMessages();
  if (elChkSelectAll.checked) {
    for (const r of visible) checkedNids.add(r.nid);
  } else {
    checkedNids.clear();
    spamHitNids.clear();
  }
  updateSpamInfoBar();
  renderMessageList();
});
document.getElementById("btn-spam-delete").addEventListener("click", deleteSelectedMessages);
document.getElementById("btn-spam-primary")?.addEventListener("click", async () => {
  const nids = Array.from(checkedNids);
  if (nids.length === 0) return;
  const role = activeFolderJunkRole();
  if (role === "junk") {
    await performNotJunkAction(activeStoreId, nids);
  } else {
    await performJunkAction(activeStoreId, nids, "block_sender");
  }
});
document.getElementById("btn-spam-menu")?.addEventListener("click", (e) => {
  e.stopPropagation();
  const role = activeFolderJunkRole();
  const items = [
    {
      label: "Tick All Flagged",
      onClick: () => {
        for (const nid of spamHitNids) checkedNids.add(nid);
        renderMessageList();
      },
    },
    {
      label: "Untick All",
      onClick: () => {
        checkedNids.clear();
        spamHitNids.clear();
        spamHitReasons.clear();
        updateSpamInfoBar();
        renderMessageList();
      },
    },
    {
      label: "Check Again Now",
      onClick: () => maybeRunAutoSpamCheck(activeStoreId, activeFolderNid, activeFolderName, true),
    },
    { sep: true },
    {
      label: role === "junk" ? "Clean Junk Folder Now…" : "Junk & Inbox Cleaner Rules…",
      onClick: () => (role === "junk" ? openCleanJunkModal(activeStoreId) : openBackstage("security")),
    },
    {
      label: "Junk E-mail Options…",
      onClick: () => openJunkOptionsModal(),
    },
    { sep: true },
    {
      label: "Turn Off Automatic Inbox Spam Check",
      danger: true,
      onClick: async () => {
        try {
          const bundle = await invoke("get_junk_options");
          bundle.cleaner.inbox_spam_check_enabled = false;
          await invoke("save_junk_cleaner_config", { config: bundle.cleaner });
          spamHitNids.clear();
          spamHitReasons.clear();
          updateSpamInfoBar();
          renderMessageList();
          log("Turned off automatic Inbox Spam Check (re-enable anytime under File → Junk & Security).", "warn");
        } catch (err) {
          log(`Failed updating cleaner settings: ${err}`, "err");
        }
      },
    },
  ];
  openPopupMenu(e.currentTarget, items);
});
document.getElementById("btn-spam-block-delete").addEventListener("click", async () => {
  const nids = Array.from(checkedNids);
  for (const nid of nids) {
    const row = activeMessages.find((r) => r.nid === nid);
    if (row && row.sender && row.sender.includes("@")) {
      try {
        await invoke("mark_sender_blocked", { email: row.sender });
      } catch (_) {}
    }
  }
  await deleteSelectedMessages();
});
document.getElementById("btn-spam-dismiss").addEventListener("click", () => {
  spamHitNids.clear();
  updateSpamInfoBar();
});

// Load More Older Messages button
elBtnLoadMore?.addEventListener("click", async () => {
  if (!activeStoreId || activeFolderNid === null) return;
  elBtnLoadMore.disabled = true;
  const orig = elBtnLoadMore.textContent;
  elBtnLoadMore.textContent = "Loading…";
  setStatus("Fetching older messages from server…");
  try {
    const res = await invoke("load_more_folder_messages", {
      storeId: activeStoreId,
      folderNid: activeFolderNid,
    });
    log(res.message, res.ok ? "ok" : "warn");
    await refreshStoresAndMessages();
  } catch (e) {
    log(`Load more failed: ${e}`, "err");
  } finally {
    elBtnLoadMore.disabled = false;
    elBtnLoadMore.textContent = orig;
  }
});

// Properties Modal buttons
document.getElementById("btn-props-ok")?.addEventListener("click", closePropsModal);
document.getElementById("btn-props-x")?.addEventListener("click", closePropsModal);
elPropsModal?.addEventListener("click", (e) => {
  if (e.target === elPropsModal) closePropsModal();
});
document.getElementById("btn-props-copy-headers")?.addEventListener("click", async () => {
  const txt = elPropsHeaders?.textContent || "";
  if (!txt) return;
  try {
    await navigator.clipboard.writeText(txt);
    setStatus("Copied internet headers to clipboard.");
  } catch (_) {
    setStatus("Could not copy headers to clipboard.");
  }
});

// Reading Pane Buttons
elBtnPlainText.addEventListener("click", () => {
  showPlainText = !showPlainText;
  updateReadingBodyMode();
});
elBtnOpenPopout?.addEventListener("click", () => {
  if (activeMsgNid !== null) openMessagePopout(activeMsgStoreId, activeMsgNid);
});
elBtnEditDraft.addEventListener("click", () => {
  if (activeMsgNid !== null) openCompose({ storeId: activeMsgStoreId, draftNid: activeMsgNid });
});
document.getElementById("btn-reader-more").addEventListener("click", (e) => {
  e.stopPropagation();
  if (activeMsgNid === null) return;
  openPopupMenu(e.currentTarget, [
    { label: "Open in New Window", onClick: () => openMessagePopout(activeMsgStoreId, activeMsgNid) },
    { label: "Export as EML…", onClick: () => exportMessageAsEml(activeMsgStoreId, activeMsgNid, activeRenderedMsg?.subject) },
    { label: "Message Properties…", onClick: () => showMessageProperties(activeMsgStoreId, activeMsgNid) },
    { sep: true },
    { label: "Mark as Unread", onClick: toggleUnreadSelected },
    { label: "Flag for Follow Up", onClick: () => setFlagSelected(2) },
    { label: "Clear Flag", onClick: () => setFlagSelected(0) },
    { sep: true },
    { label: "Add Sender to Safe Senders", onClick: () => markCurrentSender("safe") },
    { label: "Block Sender", onClick: () => markCurrentSender("blocked") },
    { sep: true },
    { label: "Delete Message", danger: true, onClick: deleteSelectedMessages },
  ]);
});
document.getElementById("btn-reply").addEventListener("click", () => {
  if (activeMsgNid !== null) openCompose({ storeId: activeMsgStoreId, mode: "reply", sourceNid: activeMsgNid });
});
document.getElementById("btn-reply-all").addEventListener("click", () => {
  if (activeMsgNid !== null) openCompose({ storeId: activeMsgStoreId, mode: "reply_all", sourceNid: activeMsgNid });
});
document.getElementById("btn-forward").addEventListener("click", () => {
  if (activeMsgNid !== null) openCompose({ storeId: activeMsgStoreId, mode: "forward", sourceNid: activeMsgNid });
});
document.getElementById("btn-load-external").addEventListener("click", () => {
  if (activeMsgNid !== null) openMessage(activeMsgStoreId, activeMsgNid, true);
});
document.getElementById("btn-trust-sender").addEventListener("click", async () => {
  if (!activeRenderedMsg?.sender_email) return;
  try {
    const msg = await invoke("trust_sender", { email: activeRenderedMsg.sender_email });
    log(msg, "ok");
    openMessage(activeMsgStoreId, activeMsgNid, true);
  } catch (e) {
    log(`Trust sender failed: ${e}`, "err");
  }
});
document.getElementById("btn-trust-domain").addEventListener("click", async () => {
  if (!activeRenderedMsg?.sender_email) return;
  try {
    const msg = await invoke("trust_domain", { domain: activeRenderedMsg.sender_email });
    log(msg, "ok");
    openMessage(activeMsgStoreId, activeMsgNid, true);
  } catch (e) {
    log(`Trust domain failed: ${e}`, "err");
  }
});
document.getElementById("btn-safe-sender").addEventListener("click", () => markCurrentSender("safe"));
document.getElementById("btn-block-sender").addEventListener("click", () => markCurrentSender("blocked"));

elZoomSlider.addEventListener("input", (e) => applyReaderZoom(e.target.value));
document.getElementById("btn-zoom-out")?.addEventListener("click", () => applyReaderZoom(readerZoom - 10));
document.getElementById("btn-zoom-in")?.addEventListener("click", () => applyReaderZoom(readerZoom + 10));
elZoomPct?.addEventListener("click", () => applyReaderZoom(100));

// Backstage buttons
document.getElementById("btn-signin-ms").addEventListener("click", () => startOAuthSignIn("microsoft"));
document.getElementById("btn-signin-google").addEventListener("click", () => startOAuthSignIn("google"));
document.getElementById("btn-save-oauth").addEventListener("click", async () => {
  try {
    await invoke("save_oauth_config", {
      microsoftClientId: document.getElementById("oauth-ms-client").value,
      microsoftTenant: document.getElementById("oauth-ms-tenant").value,
      googleClientId: document.getElementById("oauth-google-client").value,
      googleClientSecret: document.getElementById("oauth-google-secret").value,
    });
    document.getElementById("oauth-google-secret").value = "";
    log("Saved OAuth client override.", "ok");
    await refreshAccountsView();
  } catch (e) {
    log(`Save OAuth failed: ${e}`, "err");
  }
});
document.getElementById("bs-btn-open-pst").addEventListener("click", openReadOnlyPst);
document.getElementById("bs-btn-sample-pst").addEventListener("click", openSamplePst);
document.getElementById("bs-btn-verify-pst").addEventListener("click", () => runVerifyPst(activeStoreId));
document.getElementById("btn-import-ost-junk").addEventListener("click", async () => {
  try {
    const picked = await dialog.open({
      multiple: false,
      title: "Select Outlook .ost or .pst (Read-Only Junk Lists Import)",
      filters: [{ name: "Outlook Data Files", extensions: ["ost", "pst"] }],
    });
    if (!picked) return;
    const msg = await invoke("import_ost_junk_lists", { path: String(picked) });
    log(msg, "ok");
    await refreshAccountsView();
  } catch (e) {
    log(`OST Junk import failed: ${e}`, "err");
  }
});
document.getElementById("bs-btn-secret-probe").addEventListener("click", runSecretProbe);
document.getElementById("bs-btn-clear-log").addEventListener("click", () => {
  elDiagLog.innerHTML = "";
});

// Keyboard shortcuts
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    closePopupMenu();
    if (window.OOCalendar?.isEditorOpen?.()) {
      window.OOCalendar.closeEditor();
      return;
    }
    if (window.OOPeople?.isEditorOpen?.()) {
      window.OOPeople.closeEditor();
      return;
    }
    if (elSignaturesModal && !elSignaturesModal.classList.contains("hidden")) {
      closeSignaturesModal();
      return;
    }
    if (elEditorOptionsModal && !elEditorOptionsModal.classList.contains("hidden")) {
      closeEditorOptionsModal();
      return;
    }
    if (elReadingPaneModal && !elReadingPaneModal.classList.contains("hidden")) {
      closeReadingPaneOptionsModal();
      return;
    }
    if (elOutlookOptionsModal && !elOutlookOptionsModal.classList.contains("hidden")) {
      closeOutlookOptionsModal();
      return;
    }
    if (elDataFileSettingsModal && !elDataFileSettingsModal.classList.contains("hidden")) {
      closeDataFileSettingsModal();
      return;
    }
    if (elAccountSettingsModal && !elAccountSettingsModal.classList.contains("hidden")) {
      closeAccountSettingsModal();
      return;
    }
    if (elJunkOptionsModal && !elJunkOptionsModal.classList.contains("hidden")) {
      closeJunkOptionsModal();
      return;
    }
    if (elCleanJunkModal && !elCleanJunkModal.classList.contains("hidden")) {
      closeCleanJunkModal();
      return;
    }
    if (elPropsModal && !elPropsModal.classList.contains("hidden")) {
      closePropsModal();
      return;
    }
    if (elMoveCopyModal && !elMoveCopyModal.classList.contains("hidden")) {
      closeMoveCopyModal();
      return;
    }
    if (!elAboutModal.classList.contains("hidden")) {
      closeAboutModal();
      return;
    }
    if (!elBackstage.classList.contains("hidden")) {
      closeBackstage();
      return;
    }
  }
  if (
    e.target &&
    (e.target.tagName === "INPUT" ||
      e.target.tagName === "TEXTAREA" ||
      e.target.tagName === "SELECT" ||
      e.target.isContentEditable)
  ) {
    return;
  }
  if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "v") {
    const nids = getEffectiveTargetNids();
    const srcSid = getEffectiveTargetStoreId();
    if (nids.length > 0 && srcSid) {
      e.preventDefault();
      openMoveCopyModal({ srcStoreId: srcSid, nids, isCopy: false });
    }
  } else if (e.ctrlKey && e.key.toLowerCase() === "f") {
    e.preventDefault();
    elSearchInput.focus();
    elSearchInput.select();
  } else if (e.ctrlKey && e.key.toLowerCase() === "n") {
    e.preventDefault();
    openCompose();
  } else if (e.ctrlKey && e.key.toLowerCase() === "r" && activeMsgNid !== null) {
    e.preventDefault();
    openCompose({ storeId: activeMsgStoreId, mode: "reply", sourceNid: activeMsgNid });
  } else if (e.ctrlKey && e.key.toLowerCase() === "q" && activeMsgNid !== null) {
    e.preventDefault();
    setReadStateFor(getEffectiveTargetStoreId(), getEffectiveTargetNids(), true);
  } else if (e.ctrlKey && e.key.toLowerCase() === "u" && activeMsgNid !== null) {
    e.preventDefault();
    setReadStateFor(getEffectiveTargetStoreId(), getEffectiveTargetNids(), false);
  } else if (e.key === "Delete") {
    e.preventDefault();
    deleteSelectedMessages();
  } else if (e.key === "F9") {
    e.preventDefault();
    triggerAccountSync(null);
  } else if (e.ctrlKey && e.key.toLowerCase() === "a" && activeMainView === "mail") {
    e.preventDefault();
    const visible = getVisibleOrderedRowNids();
    for (const nid of visible) checkedNids.add(nid);
    syncSelectionVisuals();
  } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    const ordered = getVisibleOrderedRowNids();
    if (ordered.length === 0) return;
    e.preventDefault();
    const curNid =
      e.shiftKey && shiftDragState?.lastTargetNid != null
        ? shiftDragState.lastTargetNid
        : activeMsgNid;
    const curIdx = ordered.indexOf(curNid);
    const nextIdx =
      e.key === "ArrowDown"
        ? Math.min(ordered.length - 1, curIdx < 0 ? 0 : curIdx + 1)
        : Math.max(0, curIdx < 0 ? 0 : curIdx - 1);
    const targetNid = ordered[nextIdx];
    const target = activeMessages.find((r) => r.nid === targetNid);
    if (target) {
      if (e.shiftKey) {
        const anchor =
          selectionAnchorNid !== null && ordered.includes(selectionAnchorNid)
            ? selectionAnchorNid
            : activeMsgNid !== null && ordered.includes(activeMsgNid)
              ? activeMsgNid
              : target.nid;
        selectionAnchorNid = anchor;
        activeMsgNid = target.nid;
        activeMsgStoreId = target._store_id || activeStoreId;
        selectRangeBetween(anchor, target.nid, false);
        elMsgList.querySelectorAll(".msg-row").forEach((r) => {
          r.classList.toggle("active", Number(r.dataset.msgNid) === target.nid);
        });
      } else {
        if (checkedNids.size > 0 && spamHitNids.size === 0) {
          checkedNids.clear();
          syncSelectionVisuals();
        }
        selectionAnchorNid = target.nid;
        openMessage(target._store_id || activeStoreId, target.nid, false);
      }
      const rowEl = elMsgList.querySelector(`.msg-row[data-msg-nid="${target.nid}"]`);
      if (rowEl) rowEl.scrollIntoView({ block: "nearest" });
    }
  } else if (e.key === " ") {
    if (cachedAppSettings?.options?.read_pane_single_key_reading === false) return;
    e.preventDefault();
    const scroller =
      !elReaderPlainText.classList.contains("hidden")
        ? elReaderPlainText
        : elMsgList;
    const step = Math.round(scroller.clientHeight * 0.8) * (e.shiftKey ? -1 : 1);
    scroller.scrollBy({ top: step, behavior: "smooth" });
  }
});

// ==================== STARTUP & TAURI LISTENERS ====================
async function setupListeners() {
  try {
    await listen("tauri://drag-drop", (event) => {
      const paths = event.payload?.paths || [];
      log(`OS Drag & Drop received ${paths.length} file(s): ${paths.join(", ")}`, "ok");
    });
    await listen("second-instance", (event) => {
      const p = event.payload || {};
      elBadgeSingle.textContent = `Single-instance: ${p.count || 1}`;
      elBadgeSingle.className = "pill-badge pill-ok";
      log(`Single-instance focused main window (#${p.count}).`, "ok");
    });
    await listen("sync-status", (event) => {
      const txt = String(event.payload || "");
      if (!txt) return;
      if (txt.startsWith("✓")) {
        const nowTime = new Date().toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
        elStatusSync.textContent = `${txt} · ${nowTime}`;
      } else {
        elStatusSync.textContent = txt;
      }
    });
    await listen("store-updated", async () => {
      await refreshStoresAndMessages();
    });
    await listen("compose-sent", async (event) => {
      if (event.payload) log(String(event.payload), "ok");
      await refreshStoresAndMessages();
    });
    await listen("accounts-updated", async () => {
      await refreshAccountsView();
      if (activeMainView === "calendar") window.OOCalendar?.onActivate();
      if (activeMainView === "people") window.OOPeople?.onActivate();
    });
    await listen("reminders-updated", (event) => {
      updateRemindersBadge(event.payload || []);
    });
    await listen("open-calendar-date", (event) => {
      const iso = String(event.payload || "");
      switchMainView("calendar");
      if (iso) {
        window.OOCalendar?.jumpToIsoDate?.(iso);
      }
    });
    await listen("calendar-updated", () => {
      if (activeMainView === "calendar") window.OOCalendar?.refreshEvents?.();
    });
    await listen("tray-open-inbox", async (event) => {
      const targetSid = typeof event.payload === "string" ? event.payload : "";
      switchMainView("mail");
      const store =
        (targetSid ? getStoreById(targetSid) : null) ||
        mountedStores[0] ||
        null;
      if (store) {
        const inbox = findFolderInStore(store, "inbox") || flattenFolders(store.folders)[0];
        if (inbox) {
          await selectFolder(store.store_id, inbox.nid, inbox.name);
        }
      }
    });
    await listen("tray-sync-now", async () => {
      await triggerAccountSync(null);
    });
  } catch (e) {
    log(`Event listener setup note: ${e}`, "warn");
  }
}

async function bootApp() {
  applyTheme(uiTheme);
  applyReaderZoom(readerZoom);
  initResizablePanes();
  syncSortUI();
  syncFilterTabsUI();

  try {
    const env = await invoke("get_env_info");
    cachedEnvInfo = env;
    elBadgeEnv.textContent = `v${env.app_version} (Rev ${env.build_revision}) · ${env.os}/${env.arch} · openpst-rs ${env.openpst_version} · ${env.xdg_session_type || "native"}`;
  } catch (_) {}

  await setupListeners();
  await refreshAccountsView();
  try {
    const initialRems = await invoke("get_reminders");
    updateRemindersBadge(initialRems);
  } catch (_) {}

  // Mount ALL connected accounts + ALL pinned PST files simultaneously!
  try {
    mountedStores = await invoke("mount_all_stores");
    updateStoreMetadata();
    renderFolderTree();
    if (mountedStores.length > 0) {
      const firstStore = mountedStores[0];
      const inbox = findFolderInStore(firstStore, "inbox") || flattenFolders(firstStore.folders)[0];
      if (inbox) {
        await selectFolder(firstStore.store_id, inbox.nid, inbox.name);
      }
    } else {
      await openSamplePst();
    }
  } catch (e) {
    log(`Startup store mount warning: ${e}`, "warn");
    await openSamplePst();
  }
}

// ==================== DRAGGABLE MODAL POPUPS ====================
function resetModalPosition(backdropEl) {
  const card = backdropEl?.querySelector(".modal-card");
  if (!card) return;
  card.dataset.dragX = "0";
  card.dataset.dragY = "0";
  card.style.transform = "";
}

function initDraggableModals() {
  document.querySelectorAll(".modal-backdrop .modal-card").forEach((card) => {
    const header = card.querySelector(".modal-header");
    if (!header) return;
    header.title = "Drag to move window";
    header.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      if (e.target && e.target.closest("button, input, select, a")) return;
      e.preventDefault();
      const startX = e.clientX;
      const startY = e.clientY;
      const baseX = Number(card.dataset.dragX || 0);
      const baseY = Number(card.dataset.dragY || 0);
      const rect = card.getBoundingClientRect();
      // Clamp bounds so the title bar stays reachable inside the viewport
      const minDx = -(rect.left - 24);
      const maxDx = window.innerWidth - rect.right - 24;
      const minDy = -(rect.top - 12);
      const maxDy = window.innerHeight - rect.top - 52;

      const onMove = (ev) => {
        const dx = Math.max(minDx, Math.min(maxDx, ev.clientX - startX));
        const dy = Math.max(minDy, Math.min(maxDy, ev.clientY - startY));
        const nx = Math.round(baseX + dx);
        const ny = Math.round(baseY + dy);
        card.dataset.dragX = String(nx);
        card.dataset.dragY = String(ny);
        card.style.transform = `translate(${nx}px, ${ny}px)`;
      };
      const onEnd = () => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onEnd);
        window.removeEventListener("pointercancel", onEnd);
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onEnd);
      window.addEventListener("pointercancel", onEnd);
    });
  });
}

// ==================== PHASE B: JUNK CLEANER, 5-TAB JUNK OPTIONS & CLEAN JUNK NOW ====================
const elJunkOptionsModal = document.getElementById("junk-options-modal");
const elCleanJunkModal = document.getElementById("clean-junk-modal");

let cachedJunkBundle = null;
let joWorkingLists = null;
let joActiveTab = "options";
let jkWorkingKeywords = null;
let cjPreviewStoreId = null;
let cjPreviewItems = [];
const cjSelectedNids = new Set();

const JO_TAB_META = {
  safe_senders: {
    desc: "E-mail from addresses or @domains on your Safe Senders List is never treated as junk.",
    placeholder: "Enter email address or @domain (e.g. friend@example.com or @trusted.org):",
  },
  safe_recipients: {
    desc: "E-mail sent to mailing lists or group addresses on your Safe Recipients List is never treated as junk.",
    placeholder: "Enter mailing list or recipient address (e.g. list@rust-lang.org):",
  },
  blocked_senders: {
    desc: "E-mail from addresses or @domains on your Blocked Senders List is always treated as junk.",
    placeholder: "Enter email address or @domain to block (e.g. spam@bad.xyz or @bad.xyz):",
  },
  blocked_tlds: {
    desc: "E-mail from sender domains ending in any of these Top-Level Domains is automatically treated as junk.",
    placeholder: "Enter Top-Level Domain (e.g. .xyz, .top, .ru, .cn):",
  },
};

function getJoEntriesForTab(lists, tab) {
  if (!lists) return [];
  if (tab === "safe_senders") {
    return [
      ...(lists.safe_senders || []),
      ...(lists.safe_domains || []).map((d) => `@${d}`),
    ].sort();
  }
  if (tab === "safe_recipients") {
    return [...(lists.safe_recipients || [])].sort();
  }
  if (tab === "blocked_senders") {
    return [
      ...(lists.blocked_senders || []),
      ...(lists.blocked_domains || []).map((d) => `@${d}`),
    ].sort();
  }
  if (tab === "blocked_tlds") {
    return [...(lists.blocked_tlds || [])].sort();
  }
  return [];
}

function renderJoTab() {
  document.querySelectorAll(".jo-tab").forEach((t) => {
    t.classList.toggle("active", t.dataset.joTab === joActiveTab);
  });
  const isOptions = joActiveTab === "options";
  document.getElementById("jo-pane-options")?.classList.toggle("hidden", !isOptions);
  document.getElementById("jo-pane-list")?.classList.toggle("hidden", isOptions);
  if (isOptions || !joWorkingLists) return;

  const meta = JO_TAB_META[joActiveTab];
  document.getElementById("jo-list-desc").textContent = meta?.desc || "";
  const needle = (document.getElementById("jo-list-search")?.value || "").trim().toLowerCase();
  const all = getJoEntriesForTab(joWorkingLists, joActiveTab);
  const filtered = needle ? all.filter((e) => e.toLowerCase().includes(needle)) : all;

  const sel = document.getElementById("jo-list-select");
  sel.innerHTML = "";
  for (const entry of filtered) {
    const opt = document.createElement("option");
    opt.value = entry;
    opt.textContent = entry;
    sel.appendChild(opt);
  }
  document.getElementById("jo-list-count").textContent =
    needle ? `Showing ${filtered.length} of ${all.length} entries` : `${all.length} entry(ies)`;
}

async function openJunkOptionsModal(initialTab = "options") {
  try {
    const bundle = await invoke("get_junk_options");
    cachedJunkBundle = bundle;
    joWorkingLists = JSON.parse(JSON.stringify(bundle.lists));
    joActiveTab = initialTab;

    const lvl = joWorkingLists.protection_level || "low";
    document.querySelectorAll("input[name='jo-level']").forEach((r) => {
      r.checked = r.value === lvl;
    });
    document.getElementById("jo-trust-contacts").checked = joWorkingLists.trust_contacts !== false;
    document.getElementById("jo-auto-add-emailed").checked = Boolean(joWorkingLists.auto_add_emailed_to_safe);
    document.getElementById("jo-perm-delete").checked = Boolean(joWorkingLists.permanently_delete_junk);
    document.getElementById("jo-list-search").value = "";

    renderJoTab();
    resetModalPosition(elJunkOptionsModal);
    elJunkOptionsModal.classList.remove("hidden");
  } catch (e) {
    log(`Failed opening Junk E-mail Options: ${e}`, "err");
  }
}

function closeJunkOptionsModal() {
  elJunkOptionsModal?.classList.add("hidden");
}

function joAddEntryToWorking(tab, rawVal) {
  const val = rawVal.trim().toLowerCase();
  if (!val || !joWorkingLists) return;
  const addUnique = (arr, item) => {
    if (!arr.includes(item)) arr.push(item);
  };
  if (tab === "safe_senders") {
    if (val.startsWith("@") || !val.includes("@")) {
      const dom = val.replace(/^@+/, "").replace(/\.+$/, "");
      if (dom) {
        joWorkingLists.blocked_domains = (joWorkingLists.blocked_domains || []).filter((d) => d !== dom);
        addUnique((joWorkingLists.safe_domains = joWorkingLists.safe_domains || []), dom);
      }
    } else {
      joWorkingLists.blocked_senders = (joWorkingLists.blocked_senders || []).filter((s) => s !== val);
      addUnique((joWorkingLists.safe_senders = joWorkingLists.safe_senders || []), val);
    }
  } else if (tab === "safe_recipients") {
    const clean = val.replace(/^@+/, "");
    if (clean) addUnique((joWorkingLists.safe_recipients = joWorkingLists.safe_recipients || []), clean);
  } else if (tab === "blocked_senders") {
    if (val.startsWith("@") || !val.includes("@")) {
      const dom = val.replace(/^@+/, "").replace(/\.+$/, "");
      if (dom) {
        joWorkingLists.safe_domains = (joWorkingLists.safe_domains || []).filter((d) => d !== dom);
        addUnique((joWorkingLists.blocked_domains = joWorkingLists.blocked_domains || []), dom);
      }
    } else {
      joWorkingLists.safe_senders = (joWorkingLists.safe_senders || []).filter((s) => s !== val);
      addUnique((joWorkingLists.blocked_senders = joWorkingLists.blocked_senders || []), val);
    }
  } else if (tab === "blocked_tlds") {
    const clean = val.replace(/^\.+/, "");
    if (clean && !clean.includes("@") && !clean.includes(" ")) {
      addUnique((joWorkingLists.blocked_tlds = joWorkingLists.blocked_tlds || []), `.${clean}`);
    }
  }
}

document.querySelectorAll(".jo-tab").forEach((btn) => {
  btn.addEventListener("click", () => {
    joActiveTab = btn.dataset.joTab;
    document.getElementById("jo-list-search").value = "";
    renderJoTab();
  });
});
document.getElementById("jo-list-search")?.addEventListener("input", renderJoTab);
document.getElementById("btn-jo-add")?.addEventListener("click", () => {
  const meta = JO_TAB_META[joActiveTab];
  const val = window.prompt(meta?.placeholder || "Enter value:");
  if (!val || !val.trim()) return;
  joAddEntryToWorking(joActiveTab, val);
  renderJoTab();
});
document.getElementById("btn-jo-remove")?.addEventListener("click", () => {
  const sel = document.getElementById("jo-list-select");
  const chosen = Array.from(sel.selectedOptions).map((o) => o.value);
  if (chosen.length === 0 || !joWorkingLists) return;
  const set = new Set(chosen);
  if (joActiveTab === "safe_senders") {
    joWorkingLists.safe_senders = (joWorkingLists.safe_senders || []).filter((s) => !set.has(s));
    joWorkingLists.safe_domains = (joWorkingLists.safe_domains || []).filter((d) => !set.has(`@${d}`));
  } else if (joActiveTab === "safe_recipients") {
    joWorkingLists.safe_recipients = (joWorkingLists.safe_recipients || []).filter((s) => !set.has(s));
  } else if (joActiveTab === "blocked_senders") {
    joWorkingLists.blocked_senders = (joWorkingLists.blocked_senders || []).filter((s) => !set.has(s));
    joWorkingLists.blocked_domains = (joWorkingLists.blocked_domains || []).filter((d) => !set.has(`@${d}`));
  } else if (joActiveTab === "blocked_tlds") {
    joWorkingLists.blocked_tlds = (joWorkingLists.blocked_tlds || []).filter((t) => !set.has(t));
  }
  renderJoTab();
});
document.getElementById("btn-jo-import")?.addEventListener("click", async () => {
  try {
    const picked = await dialog.open({
      multiple: false,
      title: `Import Outlook .txt List (${joActiveTab})`,
      filters: [{ name: "Text Files (*.txt)", extensions: ["txt"] }],
    });
    if (!picked) return;
    const msg = await invoke("import_junk_list_txt", {
      listKind: joActiveTab,
      path: String(picked),
    });
    log(msg, "ok");
    const bundle = await invoke("get_junk_options");
    joWorkingLists = JSON.parse(JSON.stringify(bundle.lists));
    renderJoTab();
  } catch (e) {
    log(`Import list failed: ${e}`, "err");
  }
});
document.getElementById("btn-jo-export")?.addEventListener("click", async () => {
  try {
    const dest = await dialog.save({
      title: `Export Outlook .txt List (${joActiveTab})`,
      defaultPath: `${joActiveTab}.txt`,
      filters: [{ name: "Text Files (*.txt)", extensions: ["txt"] }],
    });
    if (!dest) return;
    // Save current edits first so exported file matches what the user sees
    await saveWorkingJunkOptions(false);
    const msg = await invoke("export_junk_list_txt", {
      listKind: joActiveTab,
      destPath: String(dest),
    });
    log(msg, "ok");
  } catch (e) {
    log(`Export list failed: ${e}`, "err");
  }
});

async function saveWorkingJunkOptions(closeAfter = true) {
  if (!joWorkingLists) return;
  const checkedLevel = document.querySelector("input[name='jo-level']:checked")?.value || "low";
  joWorkingLists.protection_level = checkedLevel;
  joWorkingLists.trust_contacts = document.getElementById("jo-trust-contacts").checked;
  joWorkingLists.auto_add_emailed_to_safe = document.getElementById("jo-auto-add-emailed").checked;
  joWorkingLists.permanently_delete_junk = document.getElementById("jo-perm-delete").checked;
  try {
    const msg = await invoke("save_junk_options", { lists: joWorkingLists });
    log(msg, "ok");
    if (closeAfter) closeJunkOptionsModal();
    await refreshAccountsView();
    if (!document.getElementById("bs-security").classList.contains("hidden")) {
      await refreshJunkSecurityView();
    }
    if (activeStoreId && activeFolderNid !== null) {
      await maybeRunAutoSpamCheck(activeStoreId, activeFolderNid, activeFolderName, true);
    }
  } catch (e) {
    log(`Failed saving Junk E-mail Options: ${e}`, "err");
  }
}

document.getElementById("btn-jo-save")?.addEventListener("click", () => saveWorkingJunkOptions(true));
document.getElementById("btn-jo-cancel")?.addEventListener("click", closeJunkOptionsModal);
document.getElementById("btn-jo-x")?.addEventListener("click", closeJunkOptionsModal);
elJunkOptionsModal?.addEventListener("click", (e) => {
  if (e.target === elJunkOptionsModal) closeJunkOptionsModal();
});

// ---- CLEAN JUNK NOW PREVIEW MODAL ----
function renderCleanJunkList() {
  const box = document.getElementById("cj-list");
  box.innerHTML = "";
  document.getElementById("cj-selected-count").textContent =
    `${cjSelectedNids.size} of ${cjPreviewItems.length} selected`;
  document.getElementById("btn-cj-run").disabled = cjSelectedNids.size === 0;
  if (cjPreviewItems.length === 0) {
    box.innerHTML = `<div class="empty-state" style="padding:18px;">No messages in Junk Email matched the Junk Cleaner rules.</div>`;
    return;
  }
  for (const item of cjPreviewItems) {
    const row = document.createElement("label");
    row.className = "cj-row";
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = cjSelectedNids.has(item.nid);
    cb.addEventListener("change", () => {
      if (cb.checked) cjSelectedNids.add(item.nid);
      else cjSelectedNids.delete(item.nid);
      document.getElementById("cj-selected-count").textContent =
        `${cjSelectedNids.size} of ${cjPreviewItems.length} selected`;
      document.getElementById("btn-cj-run").disabled = cjSelectedNids.size === 0;
    });
    const meta = document.createElement("div");
    meta.style.flex = "1";
    meta.style.minWidth = "0";
    const top = document.createElement("div");
    top.style.fontWeight = "600";
    top.textContent = `${item.sender || "(Unknown)"} — ${item.subject || "(No subject)"}`;
    const sub = document.createElement("div");
    sub.style.fontSize = "11.5px";
    sub.style.color = "var(--text-muted)";
    sub.textContent = `${item.reason}${item.received_iso ? ` · ${formatReaderDate(item.received_iso)}` : ""}`;
    meta.appendChild(top);
    meta.appendChild(sub);
    row.appendChild(cb);
    row.appendChild(meta);
    box.appendChild(row);
  }
}

async function openCleanJunkModal(storeId = null) {
  const sid = storeId || activeStoreId;
  if (!sid) {
    log("Open or sign in to a mailbox first.", "warn");
    return;
  }
  cjPreviewStoreId = sid;
  cjPreviewItems = [];
  cjSelectedNids.clear();
  document.getElementById("cj-title").textContent = "Clean Junk Now";
  document.getElementById("cj-subtitle").textContent = "Scanning Junk Email folder…";
  document.getElementById("cj-list").innerHTML = `<div class="empty-state" style="padding:18px;">Scanning…</div>`;
  document.getElementById("btn-cj-run").disabled = true;
  resetModalPosition(elCleanJunkModal);
  elCleanJunkModal.classList.remove("hidden");

  try {
    const res = await invoke("preview_clean_junk", { storeId: sid });
    cjPreviewStoreId = res.store_id;
    cjPreviewItems = res.items || [];
    for (const it of cjPreviewItems) cjSelectedNids.add(it.nid);
    document.getElementById("cj-title").textContent = `Clean Junk Now — ${res.store_name}`;
    document.getElementById("cj-subtitle").textContent =
      `Scanned ${res.scanned} item(s) in Junk Email; ${cjPreviewItems.length} matched Junk Cleaner rules.`;
    renderCleanJunkList();
  } catch (e) {
    document.getElementById("cj-subtitle").textContent = String(e);
    document.getElementById("cj-list").innerHTML = `<div class="empty-state" style="padding:18px;">${String(e)}</div>`;
  }
}

function closeCleanJunkModal() {
  elCleanJunkModal?.classList.add("hidden");
}

document.getElementById("btn-cj-all")?.addEventListener("click", () => {
  for (const it of cjPreviewItems) cjSelectedNids.add(it.nid);
  renderCleanJunkList();
});
document.getElementById("btn-cj-none")?.addEventListener("click", () => {
  cjSelectedNids.clear();
  renderCleanJunkList();
});
document.getElementById("btn-cj-cancel")?.addEventListener("click", closeCleanJunkModal);
document.getElementById("btn-cj-x")?.addEventListener("click", closeCleanJunkModal);
elCleanJunkModal?.addEventListener("click", (e) => {
  if (e.target === elCleanJunkModal) closeCleanJunkModal();
});
document.getElementById("btn-cj-run")?.addEventListener("click", async () => {
  const nids = Array.from(cjSelectedNids);
  if (!cjPreviewStoreId || nids.length === 0) return;
  try {
    const res = await invoke("execute_clean_junk", {
      storeId: cjPreviewStoreId,
      msgNids: nids,
    });
    log(res.message, res.ok ? "ok" : "warn");
    closeCleanJunkModal();
    await refreshStoresAndMessages();
    if (!document.getElementById("bs-security").classList.contains("hidden")) {
      await refreshJunkCleanerLog();
    }
  } catch (e) {
    log(`Clean Junk failed: ${e}`, "err");
  }
});

// ---- BACKSTAGE: JUNK CLEANER, 19 RULES (JUNK vs INBOX), KEYWORDS & LOG ----
const RULE_ID_TO_FIELD = {
  HighImportance: "delete_high_importance",
  MissingTo: "delete_missing_to",
  OnBehalfOf: "delete_on_behalf_of",
  Flagged: "delete_flagged",
  WithBcc: "delete_with_bcc",
  NotToMe: "delete_not_to_me",
  Unauthenticated: "delete_unauthenticated",
  FakeSenderAddress: "delete_fake_sender_address",
  Impersonation: "delete_impersonation",
  HiddenText: "delete_hidden_text",
  Invitations: "delete_invitations",
  Crowd: "delete_crowd",
  ForeignScript: "delete_foreign_script",
  UsernameInSubject: "delete_username_in_subject",
  EmojiSubject: "delete_emoji_subject",
  Bulk: "delete_bulk",
  FreeMail: "delete_free_mail",
  RandomCode: "delete_random_code",
  RandomMailer: "delete_random_mailer",
};

let jcRulesTab = "junk"; // "junk" | "inbox"
let jcWorkingCleaner = null;

function renderRulesGridForCurrentTab() {
  const rulesBox = document.getElementById("jc-rules-grid");
  if (!rulesBox || !cachedJunkBundle || !jcWorkingCleaner) return;
  const activeSet = jcRulesTab === "inbox" ? jcWorkingCleaner.inbox_rules : jcWorkingCleaner.junk_rules;
  document.getElementById("btn-rules-tab-junk")?.classList.toggle("btn-primary", jcRulesTab === "junk");
  document.getElementById("btn-rules-tab-inbox")?.classList.toggle("btn-primary", jcRulesTab === "inbox");
  const descEl = document.getElementById("jc-rules-tab-desc");
  if (descEl) {
    descEl.textContent =
      jcRulesTab === "inbox"
        ? "Rules applied to your Inbox (Automatic Inbox Spam Check). Separate from Junk Cleaner so rules like Flagged or Not addressed to you suit Junk Email without cluttering your Inbox."
        : "Rules applied to your Junk Email folder (Clean Junk Now, Junk Email marks, and automatic cleaning). Any checked rule matches immediately.";
  }
  document.getElementById("jc-crowd-size").value = String(activeSet.crowd_size || 10);
  document.getElementById("jc-bulk-level").value = String(activeSet.bulk_level || 5);

  rulesBox.innerHTML = "";
  for (const r of cachedJunkBundle.rule_catalog || []) {
    const field = RULE_ID_TO_FIELD[r.id];
    const lbl = document.createElement("label");
    lbl.className = "jc-rule-item";
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.dataset.ruleId = r.id;
    cb.checked = Boolean(field && activeSet[field]);
    cb.addEventListener("change", () => {
      if (field) activeSet[field] = cb.checked;
    });
    const meta = document.createElement("div");
    meta.className = "jc-rule-meta";
    const title = document.createElement("div");
    title.className = "jc-rule-title";
    title.textContent = `${r.name}`;
    const desc = document.createElement("div");
    desc.className = "jc-rule-desc";
    desc.textContent = `[${r.category}] ${r.description}`;
    meta.appendChild(title);
    meta.appendChild(desc);
    lbl.appendChild(cb);
    lbl.appendChild(meta);
    rulesBox.appendChild(lbl);
  }
}

function captureCurrentRuleNumericInputs() {
  if (!jcWorkingCleaner) return;
  const activeSet = jcRulesTab === "inbox" ? jcWorkingCleaner.inbox_rules : jcWorkingCleaner.junk_rules;
  activeSet.crowd_size = Math.max(2, Math.min(100, Number(document.getElementById("jc-crowd-size")?.value) || 10));
  activeSet.bulk_level = Math.max(1, Math.min(9, Number(document.getElementById("jc-bulk-level")?.value) || 5));
}

function renderKeywordsEditor() {
  const listEl = document.getElementById("jk-list");
  const commaEl = document.getElementById("jk-comma-input");
  if (!listEl || !jkWorkingKeywords) return;
  const kws = jkWorkingKeywords.keywords || [];
  if (commaEl) {
    commaEl.value = kws.map((k) => k.phrase).join(", ");
  }
  listEl.innerHTML = "";
  if (kws.length === 0) {
    listEl.innerHTML = `<div class="empty-state" style="padding:12px;">No From-line junk keywords configured yet. Type comma-separated keywords above or click <strong>Import Original OpenOutlook Rules &amp; Keywords</strong>.</div>`;
    return;
  }
  kws.forEach((kw, idx) => {
    const row = document.createElement("div");
    row.className = "jk-row";
    const phrase = document.createElement("span");
    phrase.textContent = kw.phrase;
    const btnDel = document.createElement("button");
    btnDel.type = "button";
    btnDel.className = "btn btn-small";
    btnDel.textContent = "Remove";
    btnDel.addEventListener("click", () => {
      jkWorkingKeywords.keywords.splice(idx, 1);
      renderKeywordsEditor();
    });
    row.appendChild(phrase);
    row.appendChild(btnDel);
    listEl.appendChild(row);
  });
}

async function refreshJunkCleanerLog() {
  const box = document.getElementById("jc-log-box");
  if (!box) return;
  try {
    const lines = await invoke("get_junk_cleaner_log");
    box.innerHTML = "";
    if (!lines || lines.length === 0) {
      box.innerHTML = `<div class="log-line info">No Junk Cleaner actions logged yet.</div>`;
      return;
    }
    for (const line of lines) {
      const div = document.createElement("div");
      div.className = "log-line info";
      div.textContent = line;
      box.appendChild(div);
    }
  } catch (_) {}
}

async function refreshJunkSecurityView() {
  try {
    const bundle = await invoke("get_junk_options");
    cachedJunkBundle = bundle;
    jkWorkingKeywords = JSON.parse(JSON.stringify(bundle.keywords));
    jcWorkingCleaner = JSON.parse(JSON.stringify(bundle.cleaner));
    const cfg = jcWorkingCleaner;

    document.getElementById("jc-enabled").checked = Boolean(cfg.enabled);
    document.getElementById("jc-inbox-check").checked = Boolean(cfg.inbox_spam_check_enabled);
    document.getElementById("jc-inbox-use-kw").checked = cfg.inbox_use_keywords !== false;
    document.getElementById("jc-auto-enforce").checked = Boolean(cfg.auto_enforce_lists_enabled);
    document.getElementById("jc-auto-clean").checked = Boolean(cfg.auto_clean_junk_enabled);
    document.getElementById("jc-interval-mins").value = String(cfg.auto_clean_interval_mins || 15);
    document.getElementById("jk-path-label").textContent = `File: ${bundle.keywords_path}`;

    // Per-account toggles
    const acctsBox = document.getElementById("jc-accounts-list");
    acctsBox.innerHTML = "";
    const disabledAccts = new Set(cfg.disabled_account_ids || []);
    if (connectedAccounts.length === 0) {
      acctsBox.innerHTML = `<span style="font-size:12px;color:var(--text-muted);">No cloud accounts connected yet.</span>`;
    } else {
      for (const acct of connectedAccounts) {
        const lbl = document.createElement("label");
        lbl.className = "jc-check";
        lbl.style.marginRight = "14px";
        const cb = document.createElement("input");
        cb.type = "checkbox";
        cb.dataset.jcAcctId = acct.id;
        cb.checked = !disabledAccts.has(acct.id);
        lbl.appendChild(cb);
        lbl.appendChild(document.createTextNode(acct.email));
        acctsBox.appendChild(lbl);
      }
    }

    renderRulesGridForCurrentTab();
    renderKeywordsEditor();
    await refreshJunkCleanerLog();
  } catch (e) {
    log(`Failed loading Junk Cleaner settings: ${e}`, "err");
  }
}

async function saveCleanerAndRulesFromUi() {
  if (!jcWorkingCleaner) return;
  captureCurrentRuleNumericInputs();
  const disabledAccts = [];
  document.querySelectorAll("#jc-accounts-list input[data-jc-acct-id]").forEach((cb) => {
    if (!cb.checked) disabledAccts.push(cb.dataset.jcAcctId);
  });
  const config = {
    ...jcWorkingCleaner,
    enabled: document.getElementById("jc-enabled").checked,
    inbox_spam_check_enabled: document.getElementById("jc-inbox-check").checked,
    inbox_use_keywords: document.getElementById("jc-inbox-use-kw").checked,
    auto_enforce_lists_enabled: document.getElementById("jc-auto-enforce").checked,
    auto_clean_junk_enabled: document.getElementById("jc-auto-clean").checked,
    auto_clean_interval_mins: Number(document.getElementById("jc-interval-mins").value) || 15,
    disabled_account_ids: disabledAccts,
  };
  try {
    const saved = await invoke("save_junk_cleaner_config", { config });
    jcWorkingCleaner = JSON.parse(JSON.stringify(saved));
    if (cachedJunkBundle) cachedJunkBundle.cleaner = saved;
    log("Saved Junk Cleaner & 19-rule settings.", "ok");
  } catch (e) {
    log(`Save cleaner settings failed: ${e}`, "err");
  }
}

document.getElementById("btn-rules-tab-junk")?.addEventListener("click", () => {
  captureCurrentRuleNumericInputs();
  jcRulesTab = "junk";
  renderRulesGridForCurrentTab();
});
document.getElementById("btn-rules-tab-inbox")?.addEventListener("click", () => {
  captureCurrentRuleNumericInputs();
  jcRulesTab = "inbox";
  renderRulesGridForCurrentTab();
});
document.getElementById("btn-clean-junk-now")?.addEventListener("click", () => {
  closeBackstage();
  openCleanJunkModal(activeStoreId);
});
document.getElementById("btn-open-junk-options")?.addEventListener("click", () => openJunkOptionsModal("options"));
document.getElementById("btn-import-orig-oo")?.addEventListener("click", async () => {
  try {
    const msg = await invoke("import_original_openoutlook_junk");
    log(msg, "ok");
    await refreshJunkSecurityView();
    await refreshAccountsView();
  } catch (e) {
    log(`Original OpenOutlook import failed: ${e}`, "err");
  }
});
document.getElementById("btn-save-cleaner-cfg")?.addEventListener("click", saveCleanerAndRulesFromUi);
document.getElementById("btn-save-rules")?.addEventListener("click", saveCleanerAndRulesFromUi);
document.getElementById("btn-rules-all-on")?.addEventListener("click", () => {
  if (!jcWorkingCleaner) return;
  const activeSet = jcRulesTab === "inbox" ? jcWorkingCleaner.inbox_rules : jcWorkingCleaner.junk_rules;
  for (const field of Object.values(RULE_ID_TO_FIELD)) {
    activeSet[field] = true;
  }
  renderRulesGridForCurrentTab();
});
document.getElementById("btn-rules-defaults")?.addEventListener("click", () => {
  if (!jcWorkingCleaner || !cachedJunkBundle) return;
  const activeSet = jcRulesTab === "inbox" ? jcWorkingCleaner.inbox_rules : jcWorkingCleaner.junk_rules;
  for (const r of cachedJunkBundle.rule_catalog || []) {
    const field = RULE_ID_TO_FIELD[r.id];
    if (field) activeSet[field] = jcRulesTab === "inbox" ? Boolean(r.default_inbox_on) : Boolean(r.default_junk_on);
  }
  activeSet.crowd_size = 10;
  activeSet.bulk_level = 5;
  renderRulesGridForCurrentTab();
});
document.getElementById("btn-jk-add")?.addEventListener("click", () => {
  const phrase = document.getElementById("jk-new-phrase").value.trim().toLowerCase();
  if (!phrase || !jkWorkingKeywords) return;
  const existing = (jkWorkingKeywords.keywords || []).find((k) => k.phrase.toLowerCase() === phrase);
  if (!existing) jkWorkingKeywords.keywords.push({ phrase, weight: 100 });
  document.getElementById("jk-new-phrase").value = "";
  renderKeywordsEditor();
});
document.getElementById("btn-jk-save")?.addEventListener("click", async () => {
  if (!jkWorkingKeywords) return;
  const commaText = document.getElementById("jk-comma-input")?.value || "";
  const seen = new Set();
  const parsed = [];
  for (const rawPart of commaText.split(/[,\n\r;]+/)) {
    const p = rawPart.trim().toLowerCase();
    if (p && !seen.has(p)) {
      seen.add(p);
      parsed.push({ phrase: p, weight: 100 });
    }
  }
  jkWorkingKeywords.keywords = parsed;
  try {
    const msg = await invoke("save_junk_keywords", { keywords: jkWorkingKeywords });
    log(msg, "ok");
    renderKeywordsEditor();
    await refreshAccountsView();
  } catch (e) {
    log(`Save keywords failed: ${e}`, "err");
  }
});
document.getElementById("btn-jk-reload")?.addEventListener("click", refreshJunkSecurityView);
document.getElementById("btn-jk-open-file")?.addEventListener("click", async () => {
  try {
    const msg = await invoke("open_junk_keywords_file");
    log(msg, "ok");
  } catch (e) {
    log(`Open keywords file failed: ${e}`, "err");
  }
});
document.getElementById("btn-jk-import-legacy")?.addEventListener("click", async () => {
  try {
    const picked = await dialog.open({
      multiple: false,
      title: "Import OutlookJunkCleaner config.json / junk-keywords.json / junk-cleaner.json",
      filters: [{ name: "JSON Config (*.json)", extensions: ["json"] }],
    });
    if (!picked) return;
    const msg = await invoke("import_legacy_cleaner_config", { path: String(picked) });
    log(msg, "ok");
    await refreshJunkSecurityView();
    await refreshAccountsView();
  } catch (e) {
    log(`Legacy import failed: ${e}`, "err");
  }
});
document.getElementById("btn-jc-refresh-log")?.addEventListener("click", refreshJunkCleanerLog);

// ==================== CLASSIC OUTLOOK BACKSTAGE CONTROLLERS ====================
function getSelectedBackstageAccount() {
  const sel = document.getElementById("bs-account-select");
  const chosenId = sel?.value;
  return (
    connectedAccounts.find((a) => a.id === chosenId) ||
    connectedAccounts.find((a) => a.id === getActiveStore()?.account_id) ||
    connectedAccounts[0] ||
    null
  );
}

function updateBackstageSelectedAccountDisplay() {
  const acct = getSelectedBackstageAccount();
  const initialsEl = document.getElementById("bs-profile-initials");
  const labelEl = document.getElementById("bs-profile-label");
  const webBtn = document.getElementById("bs-weblink-btn");
  if (acct) {
    if (initialsEl) {
      initialsEl.textContent = initialsFrom(acct.display_name, acct.email);
      initialsEl.style.background = avatarColor(acct.email);
    }
    if (labelEl) labelEl.textContent = acct.display_name || acct.email;
    if (webBtn) {
      const isGoogle = String(acct.provider || "").toLowerCase() === "google";
      webBtn.textContent = isGoogle ? "https://mail.google.com/" : "https://outlook.live.com/owa/";
    }
  } else {
    if (initialsEl) initialsEl.textContent = "O";
    if (labelEl) labelEl.textContent = "No account connected";
    if (webBtn) webBtn.textContent = "https://outlook.live.com/owa/";
  }
}

function refreshBackstageInfoHeader() {
  const sel = document.getElementById("bs-account-select");
  if (sel) {
    const prev = sel.value;
    sel.innerHTML = "";
    if (connectedAccounts.length === 0) {
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = "No cloud account signed in — click + Add Account";
      sel.appendChild(opt);
    } else {
      for (const acct of connectedAccounts) {
        const opt = document.createElement("option");
        opt.value = acct.id;
        const kind =
          String(acct.provider || "").toLowerCase() === "google"
            ? "Gmail / Google"
            : "Microsoft Exchange / Outlook.com";
        opt.textContent = `${acct.email}  (${kind})`;
        sel.appendChild(opt);
      }
      if (prev && connectedAccounts.some((a) => a.id === prev)) {
        sel.value = prev;
      } else if (getActiveStore()?.account_id) {
        sel.value = getActiveStore().account_id;
      }
    }
  }
  updateBackstageSelectedAccountDisplay();

  const summaryEl = document.getElementById("bs-mailbox-storage-summary");
  if (summaryEl) {
    const acctCount = mountedStores.filter((s) => s.kind === "account").length;
    const pstCount = mountedStores.filter((s) => s.kind === "pst").length;
    summaryEl.textContent =
      `Mounted stores: ${acctCount} cloud mailbox(es) and ${pstCount} local PST archive(s). Manage data files or open read-only PST/OST files.`;
  }

  // If no accounts are signed in yet, show the Add Account drawer automatically
  const drawer = document.getElementById("bs-manage-accounts-drawer");
  if (drawer && connectedAccounts.length === 0) {
    drawer.classList.remove("hidden");
  }
}

function refreshBackstageMessagePages() {
  const hasMsg = activeMsgNid !== null && Boolean(activeRenderedMsg);
  const subj = activeRenderedMsg?.subject || "(No subject)";

  // Save As
  const saveSummary = document.getElementById("bs-saveas-summary");
  const btnSaveEml = document.getElementById("bs-btn-save-eml");
  if (saveSummary) {
    saveSummary.textContent = hasMsg
      ? `Selected message: "${subj}". Export it as a standard RFC 2822 .eml file.`
      : "Select a message in Mail first to export it as an .eml file.";
  }
  if (btnSaveEml) btnSaveEml.disabled = !hasMsg;

  // Save Attachments
  const attSummary = document.getElementById("bs-atts-summary");
  const attList = document.getElementById("bs-atts-list");
  if (attList) {
    attList.innerHTML = "";
    const visibleAtts = hasMsg ? (activeRenderedMsg.attachments || []).filter((a) => !a.hidden) : [];
    if (!hasMsg) {
      if (attSummary) attSummary.textContent = "Select a message in Mail first to view and save its attachments.";
    } else if (visibleAtts.length === 0) {
      if (attSummary) attSummary.textContent = `"${subj}" has no file attachments.`;
    } else {
      if (attSummary) attSummary.textContent = `${visibleAtts.length} attachment(s) on "${subj}":`;
      for (const att of visibleAtts) {
        const row = document.createElement("div");
        row.className = "bs-row";
        row.style.marginBottom = "0";
        const bSave = document.createElement("button");
        bSave.type = "button";
        bSave.className = "bs-action-btn";
        bSave.textContent = `📎 Save "${att.filename}" (${formatBytes(att.size) || "file"})…`;
        bSave.addEventListener("click", () => saveAttachmentAs(activeMsgStoreId, activeMsgNid, att));
        const bOpen = document.createElement("button");
        bOpen.type = "button";
        bOpen.className = "btn btn-small";
        bOpen.textContent = "Open";
        bOpen.addEventListener("click", () => openAttachmentFile(activeMsgStoreId, activeMsgNid, att));
        row.appendChild(bSave);
        row.appendChild(bOpen);
        attList.appendChild(row);
      }
    }
  }

  // Print
  const printSummary = document.getElementById("bs-print-summary");
  const btnPopout = document.getElementById("bs-btn-print-popout");
  if (printSummary) {
    printSummary.textContent = hasMsg
      ? `Selected message: "${subj}". Open in a standalone window or print.`
      : "Select a message in Mail first to open or print it.";
  }
  if (btnPopout) btnPopout.disabled = !hasMsg;
}

function refreshOfficeAccountPage() {
  const usersEl = document.getElementById("bs-office-users");
  if (usersEl) {
    usersEl.innerHTML = "";
    if (connectedAccounts.length === 0) {
      usersEl.innerHTML = `<div style="font-size:12.5px;color:var(--text-muted);">No cloud accounts signed in.</div>`;
    } else {
      for (const acct of connectedAccounts) {
        const div = document.createElement("div");
        div.style.display = "flex";
        div.style.alignItems = "center";
        div.style.gap = "10px";
        div.style.marginBottom = "8px";
        const av = document.createElement("div");
        av.className = "sender-avatar";
        av.style.width = "30px";
        av.style.height = "30px";
        av.style.fontSize = "12px";
        av.style.background = avatarColor(acct.email);
        av.textContent = initialsFrom(acct.display_name, acct.email);
        const info = document.createElement("div");
        const nm = document.createElement("div");
        nm.style.fontWeight = "600";
        nm.style.fontSize = "13px";
        nm.textContent = acct.display_name || acct.email;
        const em = document.createElement("div");
        em.style.fontSize = "12px";
        em.style.color = "var(--text-secondary)";
        em.textContent = `${acct.email} (${acct.provider})`;
        info.appendChild(nm);
        info.appendChild(em);
        div.appendChild(av);
        div.appendChild(info);
        usersEl.appendChild(div);
      }
    }
  }

  const themeSel = document.getElementById("bs-theme-select");
  if (themeSel) themeSel.value = uiTheme;

  if (cachedEnvInfo) {
    const verEl = document.getElementById("bs-office-ver-line");
    const detEl = document.getElementById("bs-office-details");
    if (verEl) {
      verEl.textContent = `Version ${cachedEnvInfo.app_version} (Rev ${cachedEnvInfo.build_revision})`;
    }
    if (detEl) {
      detEl.textContent =
        `Built ${cachedEnvInfo.build_timestamp || "—"} · openpst-rs ${cachedEnvInfo.openpst_version} (Rust engine) · ${cachedEnvInfo.os}/${cachedEnvInfo.arch} (${cachedEnvInfo.xdg_session_type || "native"})`;
    }
  }
}

document.getElementById("bs-account-select")?.addEventListener("change", updateBackstageSelectedAccountDisplay);
document.getElementById("bs-btn-add-account-toggle")?.addEventListener("click", () => {
  const drawer = document.getElementById("bs-manage-accounts-drawer");
  if (drawer) drawer.classList.toggle("hidden");
});
document.getElementById("bs-btn-info-datafiles")?.addEventListener("click", () => {
  closeBackstage();
  openAccountSettingsModal("datafiles");
});
document.getElementById("bs-tile-account-settings")?.addEventListener("click", (e) => {
  e.stopPropagation();
  const acct = getSelectedBackstageAccount();
  openPopupMenu(e.currentTarget, [
    {
      label: "Account Settings… (Email, Data Files, Junk & Inbox Cleaner)",
      onClick: () => {
        closeBackstage();
        openAccountSettingsModal("email");
      },
    },
    {
      label: "Data Files…",
      onClick: () => {
        closeBackstage();
        openAccountSettingsModal("datafiles");
      },
    },
    {
      label: acct ? `Sync ${acct.email} Now` : "Sync All Accounts",
      onClick: () => {
        closeBackstage();
        triggerAccountSync(acct ? acct.id : null);
      },
    },
    { sep: true },
    {
      label: "Manage OAuth Credentials & Sign In…",
      onClick: () => document.getElementById("bs-manage-accounts-drawer")?.classList.remove("hidden"),
    },
  ]);
});
document.getElementById("bs-weblink-btn")?.addEventListener("click", () => {
  const url = document.getElementById("bs-weblink-btn")?.textContent?.trim();
  if (url) invoke("open_external_url", { url }).catch((e) => log(`Open link failed: ${e}`, "err"));
});
document.getElementById("bs-tile-junk-rules")?.addEventListener("click", () => switchBackstageSection("security"));
document.getElementById("bs-info-clean-junk")?.addEventListener("click", () => {
  closeBackstage();
  openCleanJunkModal(activeStoreId);
});
document.getElementById("bs-info-junk-opts")?.addEventListener("click", () => openJunkOptionsModal("options"));
document.getElementById("bs-tile-tools")?.addEventListener("click", () => switchBackstageSection("open"));
document.getElementById("bs-tile-check-repair")?.addEventListener("click", () => {
  closeBackstage();
  runVerifyPst(activeStoreId);
});
document.getElementById("bs-open-btn-import-oo")?.addEventListener("click", async () => {
  try {
    const msg = await invoke("import_original_openoutlook_junk");
    log(msg, "ok");
    await refreshAccountsView();
  } catch (e) {
    log(`Import failed: ${e}`, "err");
  }
});
document.getElementById("bs-btn-save-eml")?.addEventListener("click", () => {
  exportMessageAsEml(activeMsgStoreId, activeMsgNid, activeRenderedMsg?.subject);
});
document.getElementById("bs-btn-print-popout")?.addEventListener("click", () => {
  closeBackstage();
  if (activeMsgNid !== null) openMessagePopout(activeMsgStoreId, activeMsgNid);
});
document.getElementById("bs-btn-print-now")?.addEventListener("click", () => {
  closeBackstage();
  window.print();
});
document.getElementById("bs-theme-select")?.addEventListener("change", (e) => {
  applyTheme(e.target.value);
});
document.getElementById("bs-office-about-btn")?.addEventListener("click", () => {
  closeBackstage();
  openAboutModal();
});
document.getElementById("bs-office-diag-btn")?.addEventListener("click", () => switchBackstageSection("diagnostics"));

// ==================== 4-TAB ACCOUNT SETTINGS & DATA FILES MODAL ====================
const elAccountSettingsModal = document.getElementById("account-settings-modal");
const elDataFileSettingsModal = document.getElementById("datafile-settings-modal");

let asActiveTab = "email"; // "email" | "datafiles" | "junk" | "inbox"
let asSelectedAccountId = null;
let asSelectedStoreId = null;
let asDefaultAccountId = null;
let asDataFiles = [];
let asCleanerDraft = null;
let dfsCurrentRow = null;

function accountTypeDisplay(provider) {
  const p = String(provider || "").toLowerCase();
  if (p === "google") return "Gmail (send and receive)";
  if (p === "microsoft") return "Outlook.com / Hotmail (mail and calendar)";
  return "Local Outlook Data File (.pst)";
}

function updateAsEmailToolbar() {
  const idx = connectedAccounts.findIndex((a) => a.id === asSelectedAccountId);
  const hasSel = idx >= 0;
  const isDefault = hasSel && asSelectedAccountId === asDefaultAccountId;
  document.getElementById("as-email-repair").disabled = !hasSel;
  document.getElementById("as-email-change").disabled = !hasSel;
  document.getElementById("as-email-default").disabled = !hasSel || isDefault;
  document.getElementById("as-email-remove").disabled = !hasSel;
  document.getElementById("as-email-up").disabled = !hasSel || idx <= 0;
  document.getElementById("as-email-down").disabled = !hasSel || idx >= connectedAccounts.length - 1;
}

function renderAsEmailTable() {
  const tbody = document.querySelector("#as-email-table tbody");
  if (!tbody) return;
  tbody.innerHTML = "";
  if (connectedAccounts.length === 0) {
    const tr = document.createElement("tr");
    const td = document.createElement("td");
    td.colSpan = 3;
    td.style.color = "var(--text-muted)";
    td.style.textAlign = "center";
    td.style.padding = "26px";
    td.textContent = "No email accounts connected yet. Click New… above to sign in with Microsoft or Google.";
    tr.appendChild(td);
    tbody.appendChild(tr);
    asSelectedAccountId = null;
    updateAsEmailToolbar();
    return;
  }
  if (!asSelectedAccountId || !connectedAccounts.some((a) => a.id === asSelectedAccountId)) {
    asSelectedAccountId = connectedAccounts[0].id;
  }
  for (const acct of connectedAccounts) {
    const tr = document.createElement("tr");
    const isDef = acct.id === asDefaultAccountId;
    if (acct.id === asSelectedAccountId) tr.classList.add("selected");
    const tdName = document.createElement("td");
    const wrap = document.createElement("div");
    wrap.className = "as-name-cell";
    const chk = document.createElement("span");
    chk.className = "as-default-check";
    chk.textContent = isDef ? "✓" : "";
    const nm = document.createElement("span");
    nm.textContent = acct.email;
    if (isDef) nm.style.fontWeight = "600";
    wrap.appendChild(chk);
    wrap.appendChild(nm);
    tdName.appendChild(wrap);

    const tdType = document.createElement("td");
    tdType.style.color = "var(--text-secondary)";
    tdType.textContent = accountTypeDisplay(acct.provider);

    const tdWin = document.createElement("td");
    const sel = document.createElement("select");
    sel.className = "as-window-select";
    sel.title = "How much mail this computer keeps a copy of";
    const cur = Number(acct.sync_months ?? 12);
    const opts = [[1, "1 month"], [3, "3 months"], [6, "6 months"], [12, "12 months"], [24, "24 months"], [0, "All"]];
    if (!opts.some(([m]) => m === cur)) opts.push([cur, `${cur} months`]);
    for (const [m, label] of opts) {
      const o = document.createElement("option");
      o.value = String(m);
      o.textContent = label;
      o.selected = m === cur;
      sel.appendChild(o);
    }
    sel.addEventListener("click", (e) => e.stopPropagation());
    sel.addEventListener("change", async () => {
      const months = Number(sel.value);
      const shrinks = months !== 0 && (cur === 0 || months < cur);
      if (shrinks) {
        if (!window.confirm(`Keep only the last ${months} month(s) of '${acct.email}' on this computer? Older messages are removed from this computer (they stay in the online mailbox).`)) {
          sel.value = String(cur);
          return;
        }
      }
      try {
        const msg = await invoke("set_account_sync_window", { accountId: acct.id, months });
        log(msg, "ok");
        await refreshAccountSettingsModalData();
        triggerAccountSync(acct.id);
      } catch (e) {
        log(`Changing the offline window failed: ${e}`, "err");
        sel.value = String(cur);
      }
    });
    tdWin.appendChild(sel);

    tr.appendChild(tdName);
    tr.appendChild(tdType);
    tr.appendChild(tdWin);
    tr.addEventListener("click", () => {
      asSelectedAccountId = acct.id;
      renderAsEmailTable();
    });
    tbody.appendChild(tr);
  }
  updateAsEmailToolbar();
}

function updateAsDataFilesToolbar() {
  const row = asDataFiles.find((r) => r.store_id === asSelectedStoreId) || null;
  const hasSel = Boolean(row);
  document.getElementById("as-df-settings").disabled = !hasSel;
  document.getElementById("as-df-default").disabled =
    !hasSel || row.kind !== "account" || row.is_default;
  document.getElementById("as-df-remove").disabled =
    !hasSel || (row.kind !== "pst" && row.kind !== "sample");
  document.getElementById("as-df-open-loc").disabled = !hasSel;
}

function renderAsDataFilesTable() {
  const tbody = document.querySelector("#as-df-table tbody");
  if (!tbody) return;
  tbody.innerHTML = "";
  if (asDataFiles.length === 0) {
    const tr = document.createElement("tr");
    const td = document.createElement("td");
    td.colSpan = 4;
    td.style.color = "var(--text-muted)";
    td.style.textAlign = "center";
    td.style.padding = "26px";
    td.textContent = "No data files mounted yet. Click New… or Add… above.";
    tr.appendChild(td);
    tbody.appendChild(tr);
    asSelectedStoreId = null;
    updateAsDataFilesToolbar();
    return;
  }
  if (!asSelectedStoreId || !asDataFiles.some((r) => r.store_id === asSelectedStoreId)) {
    asSelectedStoreId = asDataFiles[0].store_id;
  }
  for (const row of asDataFiles) {
    const tr = document.createElement("tr");
    if (row.store_id === asSelectedStoreId) tr.classList.add("selected");

    const tdName = document.createElement("td");
    const wrap = document.createElement("div");
    wrap.className = "as-name-cell";
    const ic = document.createElement("span");
    ic.style.fontSize = "14px";
    ic.style.opacity = "0.75";
    ic.textContent = row.kind === "account" ? "✉" : "📁";
    const nm = document.createElement("span");
    nm.textContent = row.name;
    if (row.kind === "account") nm.style.fontWeight = "600";
    wrap.appendChild(ic);
    wrap.appendChild(nm);
    tdName.appendChild(wrap);
    tdName.title = row.name;

    const tdLoc = document.createElement("td");
    tdLoc.style.color = "var(--text-secondary)";
    tdLoc.textContent = row.location;
    tdLoc.title = row.location;

    const tdSize = document.createElement("td");
    tdSize.style.color = "var(--text-secondary)";
    tdSize.textContent = formatBytes(row.size_bytes) || "—";

    const tdStatus = document.createElement("td");
    tdStatus.style.color = "var(--text-secondary)";
    const dot = document.createElement("span");
    dot.className = "as-status-dot " + (row.writable ? "ok" : "ro");
    tdStatus.appendChild(dot);
    tdStatus.appendChild(document.createTextNode(row.status));

    tr.appendChild(tdName);
    tr.appendChild(tdLoc);
    tr.appendChild(tdSize);
    tr.appendChild(tdStatus);
    tr.addEventListener("click", () => {
      asSelectedStoreId = row.store_id;
      renderAsDataFilesTable();
    });
    tr.addEventListener("dblclick", () => {
      asSelectedStoreId = row.store_id;
      openDataFileSettingsModal(row);
    });
    tbody.appendChild(tr);
  }
  updateAsDataFilesToolbar();
}

function renderAsRulesGrid(containerId, ruleSet) {
  const box = document.getElementById(containerId);
  if (!box || !cachedJunkBundle || !ruleSet) return;
  box.innerHTML = "";
  for (const r of cachedJunkBundle.rule_catalog || []) {
    const field = RULE_ID_TO_FIELD[r.id];
    const lbl = document.createElement("label");
    lbl.className = "jc-rule-item";
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = Boolean(field && ruleSet[field]);
    cb.addEventListener("change", () => {
      if (field) ruleSet[field] = cb.checked;
    });
    const meta = document.createElement("div");
    meta.className = "jc-rule-meta";
    const title = document.createElement("div");
    title.className = "jc-rule-title";
    title.textContent = r.name;
    const desc = document.createElement("div");
    desc.className = "jc-rule-desc";
    desc.textContent = `[${r.category}] ${r.description}`;
    meta.appendChild(title);
    meta.appendChild(desc);
    lbl.appendChild(cb);
    lbl.appendChild(meta);
    box.appendChild(lbl);
  }
}

function switchAsTab(tab) {
  asActiveTab = tab;
  document.querySelectorAll(".as-tab").forEach((t) => {
    t.classList.toggle("active", t.dataset.asTab === tab);
  });
  document.querySelectorAll(".as-pane").forEach((p) => {
    p.classList.toggle("hidden", p.id !== `as-pane-${tab}`);
  });
}

async function refreshAccountSettingsModalData() {
  try {
    const [accounts, settings, dataFiles, junkBundle] = await Promise.all([
      invoke("list_accounts"),
      invoke("get_settings"),
      invoke("list_data_files"),
      invoke("get_junk_options"),
    ]);
    connectedAccounts = accounts || [];
    asDefaultAccountId = settings.default_account_id || connectedAccounts[0]?.id || null;
    asDataFiles = dataFiles || [];
    cachedJunkBundle = junkBundle;
    asCleanerDraft = JSON.parse(JSON.stringify(junkBundle.cleaner));

    renderAsEmailTable();
    renderAsDataFilesTable();
    renderAsRulesGrid("as-junk-rules-grid", asCleanerDraft.junk_rules);
    renderAsRulesGrid("as-inbox-rules-grid", asCleanerDraft.inbox_rules);
    const elInboxEn = document.getElementById("as-inbox-enabled");
    const elInboxKw = document.getElementById("as-inbox-use-kw");
    if (elInboxEn) elInboxEn.checked = Boolean(asCleanerDraft.inbox_spam_check_enabled);
    if (elInboxKw) elInboxKw.checked = asCleanerDraft.inbox_use_keywords !== false;
  } catch (e) {
    log(`Failed loading Account Settings: ${e}`, "err");
  }
}

async function openAccountSettingsModal(initialTab = "email") {
  switchAsTab(initialTab);
  resetModalPosition(elAccountSettingsModal);
  elAccountSettingsModal.classList.remove("hidden");
  await refreshAccountSettingsModalData();
}

function closeAccountSettingsModal() {
  elAccountSettingsModal?.classList.add("hidden");
}

// ---- DATA FILE SETTINGS & CHECK/REPAIR SUB-MODAL ----
function openDataFileSettingsModal(row) {
  if (!row) return;
  dfsCurrentRow = row;
  document.getElementById("dfs-title").textContent = `Data File Settings — ${row.name}`;
  const tbody = document.querySelector("#dfs-table tbody");
  tbody.innerHTML = "";
  const infoRows = [
    ["Display Name", row.name],
    ["File Path", row.location],
    ["Size on Disk", formatBytes(row.size_bytes) || "0 B"],
    ["Type", row.kind === "account" ? "Local Offline Account Mirror (.pst)" : "Outlook Data File (.pst / .ost)"],
    ["Access Status", row.status],
  ];
  for (const [k, v] of infoRows) {
    const tr = document.createElement("tr");
    const td1 = document.createElement("td");
    td1.textContent = k;
    const td2 = document.createElement("td");
    td2.textContent = v;
    td2.style.wordBreak = "break-all";
    tr.appendChild(td1);
    tr.appendChild(td2);
    tbody.appendChild(tr);
  }

  const editBox = document.getElementById("dfs-edit-box");
  if (row.can_enable_editing) {
    editBox.classList.remove("hidden");
    document.getElementById("dfs-allow-editing").checked = Boolean(row.writable);
    document.getElementById("dfs-create-bak").checked = true;
  } else {
    editBox.classList.add("hidden");
  }

  document.getElementById("btn-dfs-repair").disabled = !row.writable;
  const logEl = document.getElementById("dfs-repair-log");
  logEl.classList.add("hidden");
  logEl.textContent = "";

  resetModalPosition(elDataFileSettingsModal);
  elDataFileSettingsModal.classList.remove("hidden");
}

function closeDataFileSettingsModal() {
  elDataFileSettingsModal?.classList.add("hidden");
}

// Wire Account Settings tabs & close buttons
document.querySelectorAll(".as-tab").forEach((btn) => {
  btn.addEventListener("click", () => switchAsTab(btn.dataset.asTab));
});
document.getElementById("btn-as-close")?.addEventListener("click", closeAccountSettingsModal);
document.getElementById("btn-as-x")?.addEventListener("click", closeAccountSettingsModal);
elAccountSettingsModal?.addEventListener("click", (e) => {
  if (e.target === elAccountSettingsModal) closeAccountSettingsModal();
});

// Tab 1 (Email) toolbar buttons
document.getElementById("as-email-new")?.addEventListener("click", (e) => {
  e.stopPropagation();
  openPopupMenu(e.currentTarget, [
    {
      label: "Sign In with Microsoft (Hotmail / Outlook.com)…",
      onClick: () => {
        closeAccountSettingsModal();
        startOAuthSignIn("microsoft");
      },
    },
    {
      label: "Sign In with Google (Gmail)…",
      onClick: () => {
        closeAccountSettingsModal();
        startOAuthSignIn("google");
      },
    },
  ]);
});
document.getElementById("as-email-repair")?.addEventListener("click", () => {
  const acct = connectedAccounts.find((a) => a.id === asSelectedAccountId);
  if (!acct) return;
  closeAccountSettingsModal();
  const hint = document.getElementById("signin-email-hint");
  if (hint) hint.value = acct.email;
  startOAuthSignIn(String(acct.provider || "microsoft").toLowerCase());
});
document.getElementById("as-email-change")?.addEventListener("click", () => {
  if (!asSelectedAccountId) return;
  closeAccountSettingsModal();
  triggerAccountSync(asSelectedAccountId);
});
document.getElementById("as-email-default")?.addEventListener("click", async () => {
  if (!asSelectedAccountId) return;
  try {
    const msg = await invoke("set_default_account", { accountId: asSelectedAccountId });
    log(msg, "ok");
    await refreshAccountSettingsModalData();
  } catch (e) {
    log(`Set default failed: ${e}`, "err");
  }
});
document.getElementById("as-email-remove")?.addEventListener("click", async () => {
  const acct = connectedAccounts.find((a) => a.id === asSelectedAccountId);
  if (!acct) return;
  if (!window.confirm(`Sign out and remove '${acct.email}' from OpenOutlook?`)) return;
  try {
    const msg = await invoke("remove_account", { accountId: acct.id });
    log(msg, "warn");
    await refreshMountedStores(true);
    await refreshAccountSettingsModalData();
  } catch (e) {
    log(`Remove account failed: ${e}`, "err");
  }
});
async function moveSelectedAccount(delta) {
  const idx = connectedAccounts.findIndex((a) => a.id === asSelectedAccountId);
  const target = idx + delta;
  if (idx < 0 || target < 0 || target >= connectedAccounts.length) return;
  const ids = connectedAccounts.map((a) => a.id);
  const [moved] = ids.splice(idx, 1);
  ids.splice(target, 0, moved);
  try {
    connectedAccounts = await invoke("reorder_accounts", { accountIds: ids });
    renderAsEmailTable();
  } catch (e) {
    log(`Reorder accounts failed: ${e}`, "err");
  }
}
document.getElementById("as-email-up")?.addEventListener("click", () => moveSelectedAccount(-1));
document.getElementById("as-email-down")?.addEventListener("click", () => moveSelectedAccount(1));

// Tab 2 (Data Files) toolbar buttons
document.getElementById("as-df-new")?.addEventListener("click", async () => {
  try {
    const dest = await dialog.save({
      title: "Create New Empty Outlook Data File (.pst)",
      defaultPath: "Archive.pst",
      filters: [{ name: "Outlook Data File (*.pst)", extensions: ["pst"] }],
    });
    if (!dest) return;
    const summary = await invoke("create_new_pst", { destPath: String(dest), displayName: null });
    log(`Created new Unicode-512 PST: ${summary.display_name} (${summary.path})`, "ok");
    await refreshMountedStores(false);
    await refreshAccountSettingsModalData();
  } catch (e) {
    log(`Create PST failed: ${e}`, "err");
  }
});
document.getElementById("as-df-add")?.addEventListener("click", async () => {
  await openReadOnlyPst();
  await refreshAccountSettingsModalData();
});
document.getElementById("as-df-add-path")?.addEventListener("click", async () => {
  const path = window.prompt("Enter full path to an Outlook Data File (.pst or .ost):");
  if (!path || !path.trim()) return;
  try {
    const summary = await invoke("open_pst_by_path", { path: path.trim() });
    collapsedStores.delete(summary.store_id);
    saveCollapsedStores();
    await refreshMountedStores(false);
    await refreshAccountSettingsModalData();
    log(`Mounted PST (Read-Only): ${summary.display_name}`, "ok");
  } catch (e) {
    log(`Add by path failed: ${e}`, "err");
  }
});
document.getElementById("as-df-settings")?.addEventListener("click", () => {
  const row = asDataFiles.find((r) => r.store_id === asSelectedStoreId);
  if (row) openDataFileSettingsModal(row);
});
document.getElementById("as-df-default")?.addEventListener("click", async () => {
  const row = asDataFiles.find((r) => r.store_id === asSelectedStoreId);
  if (!row || !row.account_id) return;
  try {
    const msg = await invoke("set_default_account", { accountId: row.account_id });
    log(msg, "ok");
    await refreshAccountSettingsModalData();
  } catch (e) {
    log(`Set default failed: ${e}`, "err");
  }
});
document.getElementById("as-df-remove")?.addEventListener("click", async () => {
  const row = asDataFiles.find((r) => r.store_id === asSelectedStoreId);
  if (!row) return;
  if (!window.confirm(`Close '${row.name}' from OpenOutlook?\n\nThe file on disk will NOT be deleted.`)) return;
  try {
    const msg = await invoke("detach_store", { storeId: row.store_id });
    log(msg, "ok");
    if (activeStoreId === row.store_id) {
      activeStoreId = null;
      activeFolderNid = null;
      activeMessages = [];
      clearReadingPane();
    }
    await refreshMountedStores(true);
    await refreshAccountSettingsModalData();
  } catch (e) {
    log(`Remove data file failed: ${e}`, "err");
  }
});
document.getElementById("as-df-open-loc")?.addEventListener("click", async () => {
  const row = asDataFiles.find((r) => r.store_id === asSelectedStoreId);
  if (!row) return;
  try {
    const msg = await invoke("open_file_location", { path: row.location });
    log(msg, "ok");
  } catch (e) {
    log(`Open File Location failed: ${e}`, "err");
  }
});

// Tab 3 & 4 (Junk Cleaner / Inbox Cleaner inside Account Settings)
document.getElementById("as-junk-clean-now")?.addEventListener("click", () => {
  closeAccountSettingsModal();
  openCleanJunkModal(activeStoreId);
});
document.getElementById("as-junk-options-btn")?.addEventListener("click", () => openJunkOptionsModal("options"));
document.getElementById("as-junk-import-oo")?.addEventListener("click", async () => {
  try {
    const msg = await invoke("import_original_openoutlook_junk");
    log(msg, "ok");
    await refreshAccountSettingsModalData();
  } catch (e) {
    log(`Import failed: ${e}`, "err");
  }
});
document.getElementById("as-junk-full-settings")?.addEventListener("click", () => {
  closeAccountSettingsModal();
  openBackstage("security");
});
async function saveAsCleanerDraft() {
  if (!asCleanerDraft) return;
  asCleanerDraft.inbox_spam_check_enabled = document.getElementById("as-inbox-enabled").checked;
  asCleanerDraft.inbox_use_keywords = document.getElementById("as-inbox-use-kw").checked;
  try {
    const saved = await invoke("save_junk_cleaner_config", { config: asCleanerDraft });
    asCleanerDraft = JSON.parse(JSON.stringify(saved));
    if (cachedJunkBundle) cachedJunkBundle.cleaner = saved;
    log("Saved Cleaner rules.", "ok");
  } catch (e) {
    log(`Save Cleaner rules failed: ${e}`, "err");
  }
}
document.getElementById("as-junk-save-rules")?.addEventListener("click", saveAsCleanerDraft);
document.getElementById("as-inbox-save-rules")?.addEventListener("click", saveAsCleanerDraft);

// Data File Settings & Check/Repair sub-modal buttons
document.getElementById("btn-dfs-close")?.addEventListener("click", closeDataFileSettingsModal);
document.getElementById("btn-dfs-x")?.addEventListener("click", closeDataFileSettingsModal);
elDataFileSettingsModal?.addEventListener("click", (e) => {
  if (e.target === elDataFileSettingsModal) closeDataFileSettingsModal();
});
document.getElementById("btn-dfs-apply-edit")?.addEventListener("click", async () => {
  if (!dfsCurrentRow) return;
  const allowEditing = document.getElementById("dfs-allow-editing").checked;
  const createBackup = document.getElementById("dfs-create-bak").checked;
  try {
    const msg = await invoke("set_pst_editable_mode", {
      storeId: dfsCurrentRow.store_id,
      allowEditing,
      createBackup,
    });
    log(msg, "ok");
    await refreshMountedStores(false);
    await refreshAccountSettingsModalData();
    const updated = asDataFiles.find((r) => r.store_id === dfsCurrentRow.store_id);
    if (updated) openDataFileSettingsModal(updated);
  } catch (e) {
    log(`Toggle edit mode failed: ${e}`, "err");
  }
});
async function runDfsRepair(apply) {
  if (!dfsCurrentRow) return;
  if (
    apply &&
    !window.confirm(
      `Run opst_fix repair on '${dfsCurrentRow.name}'?\n\nThis writes structural repairs (R1–R13) directly to the file.`
    )
  ) {
    return;
  }
  const logEl = document.getElementById("dfs-repair-log");
  logEl.classList.remove("hidden");
  logEl.textContent = apply ? "Running opst_fix + check + verify…" : "Scanning PST integrity…";
  try {
    const rep = await invoke("repair_pst_store", { storeId: dfsCurrentRow.store_id, apply });
    const chkP = rep.check?.problems ?? 0;
    const verB = rep.verify?.blocks ?? 0;
    const verCrc = rep.verify?.crc_errors ?? 0;
    const verP = rep.verify?.problems ?? 0;
    const lines = [
      `${apply ? "REPAIR COMPLETE" : "SCAN COMPLETE"} — ${rep.store_name}`,
      `Check problems: ${chkP} | Verify blocks: ${verB}, CRC errors: ${verCrc}, structural problems: ${verP}`,
    ];
    if (rep.fix) {
      lines.push(`Fix summary: ${JSON.stringify(rep.fix)}`);
    }
    if (rep.check_text?.trim()) {
      lines.push("", "=== opst_check ===", rep.check_text.trim());
    }
    if (rep.verify_text?.trim()) {
      lines.push("", "=== opst_verify ===", rep.verify_text.trim());
    }
    logEl.textContent = lines.join("\n");
    log(
      `${apply ? "PST Repair" : "PST Scan"} (${rep.store_name}): check=${chkP}, blocks=${verB}, crc=${verCrc}`,
      chkP === 0 && verCrc === 0 && verP === 0 ? "ok" : "warn"
    );
  } catch (e) {
    logEl.textContent = `Error: ${e}`;
    log(`PST scan/repair failed: ${e}`, "err");
  }
}
document.getElementById("btn-dfs-scan")?.addEventListener("click", () => runDfsRepair(false));
document.getElementById("btn-dfs-repair")?.addEventListener("click", () => runDfsRepair(true));
document.getElementById("btn-dfs-open-loc")?.addEventListener("click", async () => {
  if (!dfsCurrentRow) return;
  try {
    const msg = await invoke("open_file_location", { path: dfsCurrentRow.location });
    log(msg, "ok");
  } catch (e) {
    log(`Open File Location failed: ${e}`, "err");
  }
});

// ==================== CLASSIC OUTLOOK FILE -> OPTIONS DIALOG ====================
const elOutlookOptionsModal = document.getElementById("outlook-options-modal");
const elReadingPaneModal = document.getElementById("reading-pane-options-modal");
const elEditorOptionsModal = document.getElementById("editor-options-modal");
const elSignaturesModal = document.getElementById("signatures-modal");

let optWorkingSettings = null;
let rpStandaloneMode = false;

const OPT_PLACEHOLDER_LABELS = {
  groups: ["Groups", "Microsoft 365 Groups settings are planned for a future update."],
  people: ["People", "People & contact card preferences are planned for Phase E alongside the full People module."],
  tasks: ["Tasks", "To Do / Tasks preferences are planned for a future update."],
  language: ["Language", "OpenOutlook currently uses your system display language. Multi-language proofing packs are planned for a future update."],
  accessibility: ["Accessibility", "High-contrast theme and interface text scaling are available today under the General category."],
  ribbon: ["Customize Ribbon", "Ribbon layout customization is planned for a future update."],
  qat: ["Quick Access Toolbar", "The Quick Access Toolbar currently provides Send/Receive All Folders (F9), New Email (Ctrl+N), and Delete (Del). Customization is planned for a future update."],
  addins: ["Add-ins", "OpenOutlook uses native compiled Rust crates (including the openpst-rs PST engine) instead of COM/VSTO add-ins."],
};

function setOptFeedback(msg) {
  const el = document.getElementById("opt-feedback");
  if (el) el.textContent = msg || "";
}

function selectOptionsCategory(cat) {
  document.querySelectorAll(".opt-cat-btn[data-opt-cat]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.optCat === cat);
  });
  const knownPages = ["general", "mail", "calendar", "search", "advanced", "trust"];
  for (const p of knownPages) {
    const pageEl = document.getElementById(`opt-page-${p}`);
    if (pageEl) pageEl.classList.toggle("hidden", p !== cat);
  }
  const phEl = document.getElementById("opt-page-placeholder");
  if (phEl) {
    const ph = OPT_PLACEHOLDER_LABELS[cat];
    phEl.classList.toggle("hidden", !ph);
    if (ph) {
      document.getElementById("opt-placeholder-heading").textContent = ph[0];
      document.getElementById("opt-placeholder-desc").textContent = ph[1];
    }
  }
  const scroller = document.getElementById("opt-content-scroll");
  if (scroller) scroller.scrollTop = 0;
  setOptFeedback("");
}

function selectTrustCenterTab(tab) {
  document.querySelectorAll(".tc-sub-btn[data-tc-tab]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.tcTab === tab);
  });
  document.getElementById("tc-pane-autodownload")?.classList.toggle("hidden", tab !== "autodownload");
  document.getElementById("tc-pane-privacy")?.classList.toggle("hidden", tab !== "privacy");
}

function syncOptInterlockedControls() {
  const autoSaveOn = document.getElementById("opt-autosave")?.checked;
  const autoSaveMins = document.getElementById("opt-autosave-mins");
  if (autoSaveMins) autoSaveMins.disabled = !autoSaveOn;

  const markExpOn = document.getElementById("opt-mark-expired")?.checked;
  const expDays = document.getElementById("opt-expire-days");
  if (expDays) expDays.disabled = !markExpOn;

  const newMailOn = document.getElementById("opt-new-mail-check")?.checked;
  const newMailMins = document.getElementById("opt-new-mail-mins");
  if (newMailMins) newMailMins.disabled = !newMailOn;

  const blockPics = document.getElementById("tc-dont-download-pics")?.checked;
  const subWrap = document.getElementById("tc-autodownload-subs");
  const safeCheck = document.getElementById("tc-permit-safe-senders");
  if (subWrap) subWrap.classList.toggle("subdued", !blockPics);
  if (safeCheck) safeCheck.disabled = !blockPics;
}

function renderTrustCenterTrustedLists(settings) {
  const tc = settings?.trust_center || {};
  const sendersBox = document.getElementById("tc-trusted-senders-list");
  const domainsBox = document.getElementById("tc-trusted-domains-list");
  if (sendersBox) {
    const list = tc.trusted_senders || [];
    sendersBox.innerHTML = "";
    if (list.length === 0) {
      sendersBox.innerHTML = `<div class="opt-hint-block" style="padding:6px;">No trusted image senders yet. Use "Trust Sender" on a message banner to add one.</div>`;
    } else {
      for (const email of list) {
        const row = document.createElement("div");
        row.className = "tc-trusted-item";
        const span = document.createElement("span");
        span.textContent = email;
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "btn btn-small";
        btn.textContent = "Remove";
        btn.addEventListener("click", async () => {
          try {
            const updated = await invoke("remove_trusted_sender", { email });
            cachedAppSettings = updated;
            if (optWorkingSettings) optWorkingSettings.trust_center.trusted_senders = updated.trust_center.trusted_senders;
            renderTrustCenterTrustedLists(updated);
            setOptFeedback(`Removed '${email}' from trusted senders.`);
          } catch (e) {
            setOptFeedback(`Failed: ${e}`);
          }
        });
        row.append(span, btn);
        sendersBox.appendChild(row);
      }
    }
  }
  if (domainsBox) {
    const list = tc.trusted_domains || [];
    domainsBox.innerHTML = "";
    if (list.length === 0) {
      domainsBox.innerHTML = `<div class="opt-hint-block" style="padding:6px;">No trusted image domains yet. Use "Trust Domain" on a message banner to add one.</div>`;
    } else {
      for (const domain of list) {
        const row = document.createElement("div");
        row.className = "tc-trusted-item";
        const span = document.createElement("span");
        span.textContent = domain;
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "btn btn-small";
        btn.textContent = "Remove";
        btn.addEventListener("click", async () => {
          try {
            const updated = await invoke("remove_trusted_domain", { domain });
            cachedAppSettings = updated;
            if (optWorkingSettings) optWorkingSettings.trust_center.trusted_domains = updated.trust_center.trusted_domains;
            renderTrustCenterTrustedLists(updated);
            setOptFeedback(`Removed '${domain}' from trusted domains.`);
          } catch (e) {
            setOptFeedback(`Failed: ${e}`);
          }
        });
        row.append(span, btn);
        domainsBox.appendChild(row);
      }
    }
  }
}

function setElVal(id, value) {
  const el = document.getElementById(id);
  if (el) el.value = value ?? "";
}

function setElChecked(id, checked) {
  const el = document.getElementById(id);
  if (el) el.checked = Boolean(checked);
}

function applyOutlookOptionsToUI(settings) {
  const o = settings.options || {};
  const tc = settings.trust_center || {};

  // General
  setElVal("opt-gen-theme", o.theme === "dark" ? "dark" : "light");
  setElVal("opt-gen-text-size", o.text_size || "normal");
  setElChecked("opt-gen-confirm-del", settings.confirm_permanent_delete !== false);
  setElChecked("opt-pst-backup", o.pst_backup_before_editing);

  // Mail -> Compose
  setElVal("opt-compose-format", o.compose_format === "Plain Text" ? "Plain Text" : "HTML");
  setElChecked("opt-check-spelling", o.check_spelling_before_sending !== false);
  setElChecked("opt-ignore-original", o.ignore_original_in_reply !== false);

  // Mail -> Message arrival
  setElChecked("opt-play-sound", o.play_sound);
  setElChecked("opt-change-pointer", o.change_mouse_pointer);
  setElChecked("opt-taskbar-icon", o.taskbar_envelope_icon !== false);
  setElChecked("opt-desktop-alert", o.desktop_alert);

  // Mail -> Conversation Clean Up
  setElVal("opt-cleanup-folder", o.cleanup_folder || "");
  setElChecked("opt-cleanup-recreate", o.cleanup_recreate_hierarchy);
  setElChecked("opt-cleanup-unread", o.cleanup_dont_move_unread);
  setElChecked("opt-cleanup-categorized", o.cleanup_dont_move_categorized !== false);
  setElChecked("opt-cleanup-flagged", o.cleanup_dont_move_flagged !== false);
  setElChecked("opt-cleanup-signed", o.cleanup_dont_move_signed !== false);
  setElChecked("opt-cleanup-reply", o.cleanup_reply_keeps_original !== false);

  // Mail -> Replies and forwards
  setElChecked("opt-suggested-replies", o.show_suggested_replies);
  setElChecked("opt-replies-new-win", o.open_replies_in_new_window);
  setElChecked("opt-close-original", o.close_original_when_replying);
  setElVal("opt-when-replying", o.when_replying || "Include original message text");
  setElVal("opt-when-forwarding", o.when_forwarding || "Include original message text");

  // Mail -> Save messages
  setElChecked("opt-autosave", o.auto_save_unsent !== false);
  setElVal("opt-autosave-mins", o.auto_save_minutes ?? 3);
  setElVal("opt-unsent-folder", o.unsent_save_folder || "Drafts");
  setElChecked("opt-reply-same-folder", o.reply_saves_to_same_folder);
  setElChecked("opt-save-forwarded", o.save_forwarded_messages !== false);
  setElChecked("opt-save-sent", o.save_sent_copies !== false);
  setElChecked("opt-unicode", o.use_unicode_format !== false);

  // Mail -> Send messages
  setElVal("opt-importance", o.default_importance || "Normal");
  setElVal("opt-sensitivity", o.default_sensitivity || "Normal");
  setElChecked("opt-mark-expired", o.mark_expired);
  setElVal("opt-expire-days", o.expire_after_days ?? 0);
  setElChecked("opt-default-account", o.always_use_default_account);
  setElChecked("opt-commas", o.commas_separate_recipients);
  setElChecked("opt-name-check", o.automatic_name_checking !== false);
  setElChecked("opt-delete-meetings", o.delete_meeting_responses !== false);
  setElChecked("opt-ctrl-enter", o.ctrl_enter_sends !== false);
  setElChecked("opt-autocomplete", o.use_auto_complete_list !== false);
  setElChecked("opt-warn-attachment", o.warn_missing_attachment !== false);
  setElChecked("opt-mention", o.mention_suggestions !== false);

  // Mail -> Tracking
  setElChecked("opt-req-delivery", o.request_delivery_receipt);
  setElChecked("opt-req-read", o.request_read_receipt);
  const rrPolicy = o.read_receipt_policy || "Never send a read receipt";
  document.querySelectorAll('input[name="opt-rr-policy"]').forEach((r) => {
    r.checked = r.value === rrPolicy;
  });
  setElChecked("opt-auto-meetings", o.auto_process_meetings !== false);
  setElChecked("opt-auto-update-sent", o.auto_update_sent_item !== false);
  setElChecked("opt-update-delete", o.update_then_delete_responses);
  setElChecked("opt-move-receipts", o.move_receipts_after_update);

  // Mail -> Message format
  setElChecked("opt-use-css", o.use_css !== false);
  setElChecked("opt-reduce-size", o.reduce_message_size !== false);
  setElChecked("opt-uuencode", o.uuencode_attachments);
  setElVal("opt-wrap-at", o.wrap_at_character ?? 76);
  setElChecked("opt-remove-breaks", o.remove_extra_line_breaks !== false);
  setElVal("opt-rtf-internet", o.rich_text_to_internet || "Convert to HTML format");

  // Mail -> Other
  setElChecked("opt-paste-options", o.show_paste_options !== false);
  setElChecked("opt-next-prev", o.show_next_previous_links !== false);
  setElChecked("opt-no-auto-expand", o.dont_auto_expand_conversations);
  setElVal("opt-after-move-delete", o.after_move_or_delete || "return to the current folder");
  setElChecked("opt-mark-read-deleted", o.mark_read_when_deleted);
  setElChecked("opt-highlight-flagged", o.highlight_flagged_items !== false);
  setElChecked("opt-colors-as-written", o.reader_colors_as_written !== false);

  // Calendar
  setElVal("opt-cal-start", o.calendar_work_start || "08:00");
  setElVal("opt-cal-end", o.calendar_work_end || "17:00");
  setElVal("opt-cal-def-rem", String(o.calendar_default_reminder_mins ?? 15));
  setElChecked("opt-reminder-sound", o.reminder_sound !== false);
  setElChecked("opt-show-reminders", o.show_reminders !== false);
  setElVal("opt-reminder-lookback", o.reminder_look_back_days ?? 30);
  setElVal("opt-reminder-check-mins", o.reminder_check_minutes ?? 1);

  // Search
  setElVal("opt-search-scope", o.default_search_scope || "all");
  setElChecked("opt-search-include-deleted", o.search_include_deleted);

  // Advanced
  setElChecked("opt-new-mail-check", o.new_mail_check_enabled !== false);
  setElVal("opt-new-mail-mins", o.new_mail_check_minutes ?? 3);
  setElChecked("opt-adv-empty-deleted", o.empty_deleted_on_exit);
  setElChecked("opt-adv-confirm-del", settings.confirm_permanent_delete !== false);
  setElVal("opt-webkit-gpu", o.webkit_gpu_preference || "auto");
  setElChecked("opt-webkit-disable-dmabuf", o.webkit_disable_dmabuf_on_nvidia_wayland !== false);

  // Trust Center -> Automatic Download & Privacy Options
  setElChecked("tc-dont-download-pics", tc.block_external_images !== false);
  setElChecked("tc-permit-safe-senders", tc.permit_safe_senders_download !== false);
  setElChecked("tc-dont-download-signed", tc.block_encrypted_images);
  setElVal("tc-picture-memory", String([64, 128, 256].includes(tc.picture_memory_megapixels) ? tc.picture_memory_megapixels : 64));
  setElChecked("tc-filter-pixels", tc.filter_tracking_pixels !== false);
  setElChecked("tc-filter-css-beacons", tc.filter_css_beacons !== false);
  renderTrustCenterTrustedLists(settings);

  syncOptInterlockedControls();
}

function collectOutlookOptionsFromUI() {
  const baseOpts = { ...(optWorkingSettings?.options || {}) };
  const baseTc = { ...(optWorkingSettings?.trust_center || {}) };

  const num = (id, fallback) => {
    const v = Number(document.getElementById(id)?.value);
    return Number.isFinite(v) ? Math.round(v) : fallback;
  };
  const val = (id, fallback) => document.getElementById(id)?.value || fallback;
  const chk = (id) => Boolean(document.getElementById(id)?.checked);

  const rrChecked = document.querySelector('input[name="opt-rr-policy"]:checked');

  const options = {
    ...baseOpts,
    theme: val("opt-gen-theme", "light"),
    text_size: val("opt-gen-text-size", "normal"),
    pst_backup_before_editing: chk("opt-pst-backup"),
    compose_format: val("opt-compose-format", "HTML"),
    check_spelling_before_sending: chk("opt-check-spelling"),
    ignore_original_in_reply: chk("opt-ignore-original"),
    play_sound: chk("opt-play-sound"),
    change_mouse_pointer: chk("opt-change-pointer"),
    taskbar_envelope_icon: chk("opt-taskbar-icon"),
    desktop_alert: chk("opt-desktop-alert"),
    cleanup_folder: document.getElementById("opt-cleanup-folder")?.value || "",
    cleanup_recreate_hierarchy: chk("opt-cleanup-recreate"),
    cleanup_dont_move_unread: chk("opt-cleanup-unread"),
    cleanup_dont_move_categorized: chk("opt-cleanup-categorized"),
    cleanup_dont_move_flagged: chk("opt-cleanup-flagged"),
    cleanup_dont_move_signed: chk("opt-cleanup-signed"),
    cleanup_reply_keeps_original: chk("opt-cleanup-reply"),
    show_suggested_replies: chk("opt-suggested-replies"),
    open_replies_in_new_window: chk("opt-replies-new-win"),
    close_original_when_replying: chk("opt-close-original"),
    when_replying: val("opt-when-replying", "Include original message text"),
    when_forwarding: val("opt-when-forwarding", "Include original message text"),
    auto_save_unsent: chk("opt-autosave"),
    auto_save_minutes: num("opt-autosave-mins", 3),
    unsent_save_folder: val("opt-unsent-folder", "Drafts"),
    reply_saves_to_same_folder: chk("opt-reply-same-folder"),
    save_forwarded_messages: chk("opt-save-forwarded"),
    save_sent_copies: chk("opt-save-sent"),
    use_unicode_format: chk("opt-unicode"),
    default_importance: val("opt-importance", "Normal"),
    default_sensitivity: val("opt-sensitivity", "Normal"),
    mark_expired: chk("opt-mark-expired"),
    expire_after_days: num("opt-expire-days", 0),
    always_use_default_account: chk("opt-default-account"),
    commas_separate_recipients: chk("opt-commas"),
    automatic_name_checking: chk("opt-name-check"),
    delete_meeting_responses: chk("opt-delete-meetings"),
    ctrl_enter_sends: chk("opt-ctrl-enter"),
    use_auto_complete_list: chk("opt-autocomplete"),
    warn_missing_attachment: chk("opt-warn-attachment"),
    mention_suggestions: chk("opt-mention"),
    request_delivery_receipt: chk("opt-req-delivery"),
    request_read_receipt: chk("opt-req-read"),
    read_receipt_policy: rrChecked ? rrChecked.value : "Never send a read receipt",
    auto_process_meetings: chk("opt-auto-meetings"),
    auto_update_sent_item: chk("opt-auto-update-sent"),
    update_then_delete_responses: chk("opt-update-delete"),
    move_receipts_after_update: chk("opt-move-receipts"),
    use_css: chk("opt-use-css"),
    reduce_message_size: chk("opt-reduce-size"),
    uuencode_attachments: chk("opt-uuencode"),
    wrap_at_character: num("opt-wrap-at", 76),
    remove_extra_line_breaks: chk("opt-remove-breaks"),
    rich_text_to_internet: val("opt-rtf-internet", "Convert to HTML format"),
    show_paste_options: chk("opt-paste-options"),
    show_next_previous_links: chk("opt-next-prev"),
    dont_auto_expand_conversations: chk("opt-no-auto-expand"),
    after_move_or_delete: val("opt-after-move-delete", "return to the current folder"),
    mark_read_when_deleted: chk("opt-mark-read-deleted"),
    highlight_flagged_items: chk("opt-highlight-flagged"),
    reader_colors_as_written: chk("opt-colors-as-written"),
    calendar_work_start: val("opt-cal-start", "08:00"),
    calendar_work_end: val("opt-cal-end", "17:00"),
    calendar_default_reminder_mins: num("opt-cal-def-rem", 15),
    reminder_sound: chk("opt-reminder-sound"),
    show_reminders: chk("opt-show-reminders"),
    reminder_look_back_days: num("opt-reminder-lookback", 30),
    reminder_check_minutes: num("opt-reminder-check-mins", 1),
    default_search_scope: val("opt-search-scope", "all"),
    search_include_deleted: chk("opt-search-include-deleted"),
    new_mail_check_enabled: chk("opt-new-mail-check"),
    new_mail_check_minutes: num("opt-new-mail-mins", 3),
    empty_deleted_on_exit: chk("opt-adv-empty-deleted"),
    webkit_gpu_preference: val("opt-webkit-gpu", "auto"),
    webkit_disable_dmabuf_on_nvidia_wayland: chk("opt-webkit-disable-dmabuf"),
  };

  const trustCenter = {
    ...baseTc,
    block_external_images: chk("tc-dont-download-pics"),
    permit_safe_senders_download: chk("tc-permit-safe-senders"),
    block_encrypted_images: chk("tc-dont-download-signed"),
    picture_memory_megapixels: num("tc-picture-memory", 64),
    filter_tracking_pixels: chk("tc-filter-pixels"),
    filter_css_beacons: chk("tc-filter-css-beacons"),
  };

  const confirmPermanentDelete = chk("opt-gen-confirm-del");
  return { options, trustCenter, confirmPermanentDelete };
}

async function populateGpuOptionsUI(savedPref) {
  const section = document.getElementById("opt-gpu-section");
  const select = document.getElementById("opt-webkit-gpu");
  const activeEl = document.getElementById("opt-webkit-gpu-active");
  if (!section || !select) return;

  try {
    const inv = await invoke("get_gpu_info");
    if (!inv || !inv.supported) {
      section.classList.add("hidden");
      return;
    }
    section.classList.remove("hidden");
    const want = savedPref || "auto";
    const defGpu = (inv.gpus || []).find((g) => g.is_default_display);

    select.innerHTML = "";
    const autoOpt = document.createElement("option");
    autoOpt.value = "auto";
    autoOpt.textContent = defGpu
      ? `Automatic — Default display GPU (${defGpu.model})`
      : "Automatic — Default display GPU (Recommended)";
    select.appendChild(autoOpt);

    let matchedSaved = want === "auto" || want === "system";
    for (const g of inv.gpus || []) {
      const opt = document.createElement("option");
      opt.value = g.id;
      opt.textContent = g.label;
      if (g.id === want) matchedSaved = true;
      select.appendChild(opt);
    }

    if (!matchedSaved && want) {
      const staleOpt = document.createElement("option");
      staleOpt.value = want;
      staleOpt.textContent = `Saved GPU (${want}) — not detected, falling back to default display GPU`;
      select.appendChild(staleOpt);
    }

    const sysOpt = document.createElement("option");
    sysOpt.value = "system";
    sysOpt.textContent = "System default (no GPU isolation)";
    select.appendChild(sysOpt);

    select.value = want;

    if (activeEl) {
      const dmabufNote = inv.dmabuf_disabled ? " · Multi-GPU safe mode (XWayland / DMABUF off)" : "";
      activeEl.textContent = `Active this session: ${inv.active_gpu}${dmabufNote}`;
    }
  } catch (e) {
    if (activeEl) activeEl.textContent = `GPU inventory unavailable: ${e}`;
  }
}

async function openOutlookOptionsModal(initialCategory = "general") {
  closeBackstage();
  try {
    const settings = await invoke("get_settings");
    cachedAppSettings = settings;
    optWorkingSettings = JSON.parse(JSON.stringify(settings));
  } catch (e) {
    log(`Failed loading settings: ${e}`, "err");
    return;
  }
  await populateGpuOptionsUI(optWorkingSettings?.options?.webkit_gpu_preference || "auto");
  applyOutlookOptionsToUI(optWorkingSettings);
  selectOptionsCategory(initialCategory);
  selectTrustCenterTab("autodownload");
  resetModalPosition(elOutlookOptionsModal);
  elOutlookOptionsModal.classList.remove("hidden");
}

function closeOutlookOptionsModal() {
  elOutlookOptionsModal?.classList.add("hidden");
  optWorkingSettings = null;
}

// Keep General & Advanced "confirm permanent delete" checkboxes synchronized
document.getElementById("opt-gen-confirm-del")?.addEventListener("change", (e) => {
  setElChecked("opt-adv-confirm-del", e.target.checked);
});
document.getElementById("opt-adv-confirm-del")?.addEventListener("change", (e) => {
  setElChecked("opt-gen-confirm-del", e.target.checked);
});

// Interlocked toggles
["opt-autosave", "opt-mark-expired", "opt-new-mail-check", "tc-dont-download-pics"].forEach((id) => {
  document.getElementById(id)?.addEventListener("change", syncOptInterlockedControls);
});

// Category navigation & Trust Center sub-tabs
document.querySelectorAll(".opt-cat-btn[data-opt-cat]").forEach((btn) => {
  btn.addEventListener("click", () => selectOptionsCategory(btn.dataset.optCat));
});
document.querySelectorAll(".tc-sub-btn[data-tc-tab]").forEach((btn) => {
  btn.addEventListener("click", () => selectTrustCenterTab(btn.dataset.tcTab));
});

// Planned-feature buttons inside Options show friendly feedback bar note
document.querySelectorAll("[data-planned]").forEach((btn) => {
  btn.addEventListener("click", () => {
    setOptFeedback(`${btn.dataset.planned} is planned for a future version of OpenOutlook.`);
  });
});

// File -> Options opens the classic Outlook Options dialog
document.getElementById("btn-backstage-options")?.addEventListener("click", () => {
  openOutlookOptionsModal("general");
});

document.getElementById("btn-opt-help")?.addEventListener("click", () => {
  setOptFeedback("OK saves every page to openoutlook-rust-settings.json. Cancel or Esc discards changes.");
});
document.getElementById("btn-opt-cancel")?.addEventListener("click", closeOutlookOptionsModal);
document.getElementById("btn-opt-x")?.addEventListener("click", closeOutlookOptionsModal);
elOutlookOptionsModal?.addEventListener("click", (e) => {
  if (e.target === elOutlookOptionsModal) closeOutlookOptionsModal();
});

document.getElementById("btn-opt-ok")?.addEventListener("click", async () => {
  if (!optWorkingSettings) return;
  const prevBlock = cachedAppSettings?.trust_center?.block_external_images;
  const prevSafePermit = cachedAppSettings?.trust_center?.permit_safe_senders_download;
  const prevGpuPref = cachedAppSettings?.options?.webkit_gpu_preference || "auto";
  const prevDmabuf = cachedAppSettings?.options?.webkit_disable_dmabuf_on_nvidia_wayland !== false;
  const { options, trustCenter, confirmPermanentDelete } = collectOutlookOptionsFromUI();
  try {
    const saved = await invoke("save_outlook_options", {
      options,
      trustCenter,
      confirmPermanentDelete,
    });
    applyRuntimeOptions(saved);
    closeOutlookOptionsModal();
    const gpuChanged =
      (saved.options?.webkit_gpu_preference || "auto") !== prevGpuPref ||
      (saved.options?.webkit_disable_dmabuf_on_nvidia_wayland !== false) !== prevDmabuf;
    if (gpuChanged) {
      setStatus("Outlook Options saved — restart OpenOutlook to apply GPU rendering changes.");
      log("Saved Outlook Options (restart OpenOutlook to apply new GPU selection).", "ok");
    } else {
      setStatus("Outlook Options saved.");
      log("Saved Outlook Options.", "ok");
    }
    // If Trust Center picture policy changed while a message is open, refresh the reading pane live
    if (
      activeMsgNid !== null &&
      (saved.trust_center.block_external_images !== prevBlock ||
        saved.trust_center.permit_safe_senders_download !== prevSafePermit)
    ) {
      await openMessage(activeMsgStoreId, activeMsgNid, false);
    }
  } catch (e) {
    setOptFeedback(`Could not save options: ${e}`);
    log(`Save Outlook Options failed: ${e}`, "err");
  }
});

// Quick action buttons inside General / Advanced
document.getElementById("opt-btn-open-datafiles")?.addEventListener("click", () => {
  closeOutlookOptionsModal();
  openAccountSettingsModal("datafiles");
});
document.getElementById("opt-btn-check-archive")?.addEventListener("click", () => {
  closeOutlookOptionsModal();
  runVerifyPst(activeStoreId);
});
document.getElementById("opt-btn-open-diagnostics")?.addEventListener("click", () => {
  closeOutlookOptionsModal();
  openBackstage("diagnostics");
});

async function runImportOriginalOptions() {
  try {
    const saved = await invoke("import_original_openoutlook_options");
    applyRuntimeOptions(saved);
    optWorkingSettings = JSON.parse(JSON.stringify(saved));
    applyOutlookOptionsToUI(optWorkingSettings);
    setOptFeedback("Imported options from original OpenOutlook (~/.config/OpenOutlook/options.json, read-only).");
    log("Imported options from original OpenOutlook (read-only).", "ok");
  } catch (e) {
    setOptFeedback(`Import note: ${e}`);
    log(`Import original OpenOutlook options failed: ${e}`, "warn");
  }
}
document.getElementById("opt-btn-import-orig")?.addEventListener("click", runImportOriginalOptions);
document.getElementById("opt-btn-adv-import-orig")?.addEventListener("click", runImportOriginalOptions);

// ---- Reading Pane Sub-Dialog ----
async function openReadingPaneOptionsModal(standalone = false) {
  rpStandaloneMode = standalone;
  if (standalone || !optWorkingSettings) {
    try {
      const settings = await invoke("get_settings");
      cachedAppSettings = settings;
      optWorkingSettings = JSON.parse(JSON.stringify(settings));
    } catch (e) {
      log(`Failed loading Reading Pane options: ${e}`, "err");
      return;
    }
  }
  const o = optWorkingSettings.options || {};
  setElChecked("rp-mark-on-view", o.read_pane_mark_on_view !== false);
  setElVal("rp-wait-secs", o.read_pane_wait_seconds ?? 2);
  setElChecked("rp-mark-on-sel", o.read_pane_mark_on_selection_change);
  setElChecked("rp-single-key", o.read_pane_single_key_reading !== false);
  setElChecked("rp-full-portrait", o.read_pane_full_screen_portrait !== false);
  setElChecked("rp-always-preview", o.read_pane_always_preview);
  const waitEl = document.getElementById("rp-wait-secs");
  if (waitEl) waitEl.disabled = !document.getElementById("rp-mark-on-view")?.checked;
  resetModalPosition(elReadingPaneModal);
  elReadingPaneModal.classList.remove("hidden");
}
function closeReadingPaneOptionsModal() {
  elReadingPaneModal?.classList.add("hidden");
  if (rpStandaloneMode) optWorkingSettings = null;
}
document.getElementById("rp-mark-on-view")?.addEventListener("change", (e) => {
  const waitEl = document.getElementById("rp-wait-secs");
  if (waitEl) waitEl.disabled = !e.target.checked;
});
document.getElementById("opt-btn-reading-pane")?.addEventListener("click", () => openReadingPaneOptionsModal(false));
document.getElementById("btn-rp-cancel")?.addEventListener("click", closeReadingPaneOptionsModal);
document.getElementById("btn-rp-x")?.addEventListener("click", closeReadingPaneOptionsModal);
elReadingPaneModal?.addEventListener("click", (e) => {
  if (e.target === elReadingPaneModal) closeReadingPaneOptionsModal();
});
document.getElementById("btn-rp-ok")?.addEventListener("click", async () => {
  if (!optWorkingSettings) return;
  const o = optWorkingSettings.options || {};
  o.read_pane_mark_on_view = Boolean(document.getElementById("rp-mark-on-view")?.checked);
  const w = Number(document.getElementById("rp-wait-secs")?.value);
  o.read_pane_wait_seconds = Number.isFinite(w) ? Math.max(0, Math.min(300, Math.round(w))) : 2;
  o.read_pane_mark_on_selection_change = Boolean(document.getElementById("rp-mark-on-sel")?.checked);
  o.read_pane_single_key_reading = Boolean(document.getElementById("rp-single-key")?.checked);
  o.read_pane_full_screen_portrait = Boolean(document.getElementById("rp-full-portrait")?.checked);
  o.read_pane_always_preview = Boolean(document.getElementById("rp-always-preview")?.checked);
  optWorkingSettings.options = o;

  if (rpStandaloneMode) {
    try {
      const saved = await invoke("save_outlook_options", {
        options: o,
        trustCenter: optWorkingSettings.trust_center,
        confirmPermanentDelete: optWorkingSettings.confirm_permanent_delete !== false,
      });
      applyRuntimeOptions(saved);
      setStatus("Reading Pane options saved.");
    } catch (e) {
      log(`Failed saving Reading Pane options: ${e}`, "err");
    }
  } else {
    setOptFeedback("Reading Pane options updated. Click OK to save all changes.");
  }
  closeReadingPaneOptionsModal();
});

// ---- Editor Options (Proofing) Sub-Dialog ----
function selectEditorCategory(cat) {
  document.querySelectorAll(".opt-cat-btn[data-ed-cat]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.edCat === cat);
  });
  document.getElementById("ed-page-proofing")?.classList.toggle("hidden", cat !== "proofing");
  const ph = document.getElementById("ed-page-placeholder");
  if (ph) {
    ph.classList.toggle("hidden", cat === "proofing");
    document.getElementById("ed-placeholder-heading").textContent =
      cat === "advanced" ? "Advanced" : "Accessibility";
  }
}
function openEditorOptionsModal() {
  if (!optWorkingSettings) return;
  const o = optWorkingSettings.options || {};
  setElChecked("ed-ignore-upper", o.spell_ignore_uppercase !== false);
  setElChecked("ed-ignore-nums", o.spell_ignore_numbers !== false);
  setElChecked("ed-ignore-inet", o.spell_ignore_internet_addresses !== false);
  setElChecked("ed-flag-repeated", o.spell_flag_repeated_words !== false);
  setElChecked("ed-french-accent", o.spell_french_accented_uppercase);
  setElChecked("ed-main-dict", o.spell_main_dictionary_only);
  setElVal("ed-french-mode", o.french_mode || "Traditional and new spellings");
  setElVal("ed-spanish-mode", o.spanish_mode || "Tuteo verb forms only");
  setElChecked("ed-check-typing", o.spell_check_as_you_type !== false);
  setElChecked("ed-mark-grammar", o.spell_mark_grammar_errors !== false);
  setElChecked("ed-confused-words", o.spell_frequently_confused_words !== false);
  setElChecked("ed-grammar-spell", o.spell_grammar_with_spelling);
  selectEditorCategory("proofing");
  resetModalPosition(elEditorOptionsModal);
  elEditorOptionsModal.classList.remove("hidden");
}
function closeEditorOptionsModal() {
  elEditorOptionsModal?.classList.add("hidden");
}
document.querySelectorAll(".opt-cat-btn[data-ed-cat]").forEach((btn) => {
  btn.addEventListener("click", () => selectEditorCategory(btn.dataset.edCat));
});
document.getElementById("opt-btn-editor-options")?.addEventListener("click", openEditorOptionsModal);
document.getElementById("opt-btn-spelling")?.addEventListener("click", openEditorOptionsModal);
document.getElementById("btn-ed-cancel")?.addEventListener("click", closeEditorOptionsModal);
document.getElementById("btn-ed-x")?.addEventListener("click", closeEditorOptionsModal);
elEditorOptionsModal?.addEventListener("click", (e) => {
  if (e.target === elEditorOptionsModal) closeEditorOptionsModal();
});
document.getElementById("btn-ed-ok")?.addEventListener("click", () => {
  if (!optWorkingSettings) return;
  const o = optWorkingSettings.options || {};
  o.spell_ignore_uppercase = Boolean(document.getElementById("ed-ignore-upper")?.checked);
  o.spell_ignore_numbers = Boolean(document.getElementById("ed-ignore-nums")?.checked);
  o.spell_ignore_internet_addresses = Boolean(document.getElementById("ed-ignore-inet")?.checked);
  o.spell_flag_repeated_words = Boolean(document.getElementById("ed-flag-repeated")?.checked);
  o.spell_french_accented_uppercase = Boolean(document.getElementById("ed-french-accent")?.checked);
  o.spell_main_dictionary_only = Boolean(document.getElementById("ed-main-dict")?.checked);
  o.french_mode = document.getElementById("ed-french-mode")?.value || "Traditional and new spellings";
  o.spanish_mode = document.getElementById("ed-spanish-mode")?.value || "Tuteo verb forms only";
  o.spell_check_as_you_type = Boolean(document.getElementById("ed-check-typing")?.checked);
  o.spell_mark_grammar_errors = Boolean(document.getElementById("ed-mark-grammar")?.checked);
  o.spell_frequently_confused_words = Boolean(document.getElementById("ed-confused-words")?.checked);
  o.spell_grammar_with_spelling = Boolean(document.getElementById("ed-grammar-spell")?.checked);
  optWorkingSettings.options = o;
  setOptFeedback("Editor Options updated. Click OK to save all changes.");
  closeEditorOptionsModal();
});

// ---- Signatures Sub-Dialog ----
function openSignaturesModal() {
  if (!optWorkingSettings) return;
  setElVal("sig-textarea", optWorkingSettings.options?.default_signature || "");
  resetModalPosition(elSignaturesModal);
  elSignaturesModal.classList.remove("hidden");
}
function closeSignaturesModal() {
  elSignaturesModal?.classList.add("hidden");
}
document.getElementById("opt-btn-signatures")?.addEventListener("click", openSignaturesModal);
document.getElementById("btn-sig-cancel")?.addEventListener("click", closeSignaturesModal);
document.getElementById("btn-sig-x")?.addEventListener("click", closeSignaturesModal);
elSignaturesModal?.addEventListener("click", (e) => {
  if (e.target === elSignaturesModal) closeSignaturesModal();
});
document.getElementById("btn-sig-ok")?.addEventListener("click", () => {
  if (!optWorkingSettings) return;
  optWorkingSettings.options = optWorkingSettings.options || {};
  optWorkingSettings.options.default_signature = document.getElementById("sig-textarea")?.value || "";
  setOptFeedback("Signature updated. Click OK to save all changes.");
  closeSignaturesModal();
});

// ==================== PHASE D: OUTLOOK-STYLE MOVE / COPY ITEMS MODAL ====================
const elMoveCopyModal = document.getElementById("move-copy-modal");
const elMcTitle = document.getElementById("mc-title");
const elMcSubtitle = document.getElementById("mc-subtitle");
const elMcFilter = document.getElementById("mc-filter");
const elMcTree = document.getElementById("mc-tree");
const elMcHint = document.getElementById("mc-hint");
const elMcNew = document.getElementById("btn-mc-new");
const elMcOk = document.getElementById("btn-mc-ok");

let mcState = null; // { srcStoreId, nids, isCopy, selected: { type: 'root'|'folder', storeId, folderNid, folderName } | null }

function closeMoveCopyModal() {
  elMoveCopyModal?.classList.add("hidden");
  mcState = null;
}

function updateMoveCopyButtons() {
  if (!mcState) return;
  const sel = mcState.selected;
  elMcOk.disabled = !sel || sel.type !== "folder";
  elMcNew.disabled = !sel;
  if (sel && sel.type === "folder") {
    const dstStore = getStoreById(sel.storeId);
    const cross = sel.storeId !== mcState.srcStoreId;
    elMcHint.textContent = cross
      ? `${mcState.isCopy ? "Copy" : "Move"} across stores into "${sel.folderName}" in ${dstStore?.display_name || "destination"} (destination commits before removing originals).`
      : `${mcState.isCopy ? "Copy" : "Move"} into "${sel.folderName}".`;
  } else if (sel && sel.type === "root") {
    elMcHint.textContent = `Mailbox root selected — click New… to create a top-level folder, or choose a folder below.`;
  } else {
    elMcHint.textContent = "Select a destination folder, or click New… to create one.";
  }
}

function renderMoveCopyTree() {
  if (!mcState || !elMcTree) return;
  const q = (elMcFilter?.value || "").trim().toLowerCase();
  elMcTree.innerHTML = "";

  const writableStores = mountedStores.filter((s) => s.writable);
  if (writableStores.length === 0) {
    elMcTree.innerHTML =
      '<div class="muted" style="padding:18px;text-align:center;">No writable accounts or PST files are mounted. Enable editing on a PST in Account Settings → Data Files.</div>';
    updateMoveCopyButtons();
    return;
  }

  for (const store of writableStores) {
    const flat = flattenFolders(store.folders, 0, [], store.store_id, store.ipm_root || 0);
    const visibleFolders = q
      ? flat.filter(
          (f) =>
            (f.name || "").toLowerCase().includes(q) ||
            (store.display_name || "").toLowerCase().includes(q)
        )
      : flat;
    if (q && visibleFolders.length === 0) continue;

    // Store root row (selectable as parent for New…)
    const rootNode = document.createElement("div");
    const rootSelected =
      mcState.selected?.type === "root" && mcState.selected.storeId === store.store_id;
    rootNode.className = `mc-node mc-root${rootSelected ? " selected" : ""}`;
    rootNode.innerHTML = `<span>${store.kind === "account" ? "📬" : "📁"}</span><span>${escapeHtml(store.display_name)}</span><span class="mc-node-badge">${store.kind === "account" ? "Account" : store.kind.toUpperCase()}</span>`;
    rootNode.addEventListener("click", () => {
      mcState.selected = {
        type: "root",
        storeId: store.store_id,
        folderNid: null,
        folderName: store.display_name,
      };
      renderMoveCopyTree();
    });
    elMcTree.appendChild(rootNode);

    for (const f of visibleFolders) {
      const isSameSourceFolder =
        !mcState.isCopy && store.store_id === mcState.srcStoreId && f.nid === activeFolderNid;
      const isSelected =
        mcState.selected?.type === "folder" &&
        mcState.selected.storeId === store.store_id &&
        mcState.selected.folderNid === f.nid;

      const node = document.createElement("div");
      node.className = `mc-node${isSelected ? " selected" : ""}${isSameSourceFolder ? " is-disabled" : ""}`;
      node.style.paddingLeft = `${24 + f.depth * 16}px`;
      node.innerHTML = `<span>📂</span><span>${escapeHtml(f.name)}</span>${
        f.unread_count > 0 ? `<span class="mc-node-badge">(${f.unread_count})</span>` : ""
      }`;
      if (!isSameSourceFolder) {
        node.addEventListener("click", () => {
          mcState.selected = {
            type: "folder",
            storeId: store.store_id,
            folderNid: f.nid,
            folderName: f.name,
          };
          renderMoveCopyTree();
        });
        node.addEventListener("dblclick", () => {
          mcState.selected = {
            type: "folder",
            storeId: store.store_id,
            folderNid: f.nid,
            folderName: f.name,
          };
          confirmMoveCopyModal();
        });
      }
      elMcTree.appendChild(node);
    }
  }
  updateMoveCopyButtons();
}

function openMoveCopyModal({ srcStoreId, nids, isCopy }) {
  if (!nids || nids.length === 0 || !srcStoreId) return;
  const srcStore = getStoreById(srcStoreId);
  if (!isCopy && !srcStore?.writable) {
    log(
      "Source PST is read-only — use Copy to Folder… instead, or enable editing in Account Settings → Data Files.",
      "warn"
    );
    return;
  }
  mcState = {
    srcStoreId,
    nids: [...nids],
    isCopy: Boolean(isCopy),
    selected: {
      type: "root",
      storeId: srcStore?.writable ? srcStoreId : mountedStores.find((s) => s.writable)?.store_id || srcStoreId,
      folderNid: null,
      folderName: srcStore?.display_name || "",
    },
  };
  elMcTitle.textContent = isCopy ? "Copy Items" : "Move Items";
  const noun = nids.length === 1 ? "selected item" : `${nids.length} selected items`;
  elMcSubtitle.textContent = `${isCopy ? "Copy" : "Move"} the ${noun} to folder:`;
  elMcOk.textContent = isCopy ? "Copy" : "Move";
  if (elMcFilter) elMcFilter.value = "";
  resetModalPosition(elMoveCopyModal);
  renderMoveCopyTree();
  elMoveCopyModal.classList.remove("hidden");
  elMcFilter?.focus();
}

async function confirmMoveCopyModal() {
  if (!mcState || !mcState.selected || mcState.selected.type !== "folder") return;
  const { srcStoreId, nids, isCopy, selected } = mcState;
  closeMoveCopyModal();
  await executeMessageTransfer(
    srcStoreId,
    selected.storeId,
    nids,
    selected.folderNid,
    selected.folderName,
    isCopy
  );
}

elMcFilter?.addEventListener("input", renderMoveCopyTree);
document.getElementById("btn-mc-ok")?.addEventListener("click", confirmMoveCopyModal);
document.getElementById("btn-mc-cancel")?.addEventListener("click", closeMoveCopyModal);
document.getElementById("btn-mc-x")?.addEventListener("click", closeMoveCopyModal);
elMoveCopyModal?.addEventListener("click", (e) => {
  if (e.target === elMoveCopyModal) closeMoveCopyModal();
});
document.getElementById("btn-mc-new")?.addEventListener("click", async () => {
  if (!mcState || !mcState.selected) return;
  const targetStoreId = mcState.selected.storeId;
  const parentNid = mcState.selected.type === "folder" ? mcState.selected.folderNid : null;
  const parentLabel = mcState.selected.folderName || "mailbox";
  const name = window.prompt(`Create new folder inside "${parentLabel}":`, "");
  if (!name || !name.trim()) return;
  elMcNew.disabled = true;
  elMcHint.textContent = `Creating folder "${name.trim()}"…`;
  try {
    const res = await invoke("create_folder", {
      storeId: targetStoreId,
      parentNid,
      name: name.trim(),
    });
    log(res.message, res.ok ? "ok" : "warn");
    if (res.ok) {
      mountedStores = await invoke("list_mounted_stores");
      renderFolderTree();
      if (res.nid != null) {
        mcState.selected = {
          type: "folder",
          storeId: targetStoreId,
          folderNid: res.nid,
          folderName: res.name || name.trim(),
        };
      }
      renderMoveCopyTree();
    }
  } catch (err) {
    log(`Create folder failed: ${err}`, "err");
    elMcHint.textContent = `Create folder failed: ${err}`;
  } finally {
    updateMoveCopyButtons();
  }
});

initDraggableModals();
bootApp();
