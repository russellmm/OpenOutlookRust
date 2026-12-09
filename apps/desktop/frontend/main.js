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
let mountedStores = []; // Vec<MountedStoreTree> â€” all open accounts & PSTs simultaneously!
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

// Outlook UI preferences (persisted atomically in Rust oo-domain::UiState)
let uiTheme = "light";
let listDensity = "grid"; // "grid" | "compact"
let listFilter = "all"; // "all" | "unread" | "flagged"
let sortField = "date";
let sortDir = "desc";
let groupByDate = true;
let showPlainText = false;
let readerZoom = 100;
let savedFoldersWidth = null;
let savedListWidth = null;
let activeFolderJunkRoleVal = null;

function persistUiState(patch) {
  invoke("update_ui_state", { patch }).catch(() => {});
}

const checkedNids = new Set();
const spamHitNids = new Set();
const spamHitReasons = new Map(); // nid -> reason tooltip text
let selectionAnchorNid = null;
let shiftDragState = null;
let suppressNextRowClickUntil = 0;
const collapsedGroups = new Set();
const collapsedStores = new Set();

function saveCollapsedStores() {
  persistUiState({ collapsed_stores: Array.from(collapsedStores) });
}

// Folders whose subfolders are hidden, as `${storeId}|${nid}` (remembered like Outlook's folder pane).
const collapsedFolders = new Set();

function saveCollapsedFolders() {
  persistUiState({ collapsed_folders: Array.from(collapsedFolders) });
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
// newest response paints the pane so rapid clicks/arrowing never show stale mail.
let readSeq = 0;
// The message actually shown in the reading pane (not just highlighted).
let shownMsgNid = null;
let shownMsgStoreId = null;

function applyTheme(theme, persist = true) {
  uiTheme = theme === "dark" ? "dark" : "light";
  if (uiTheme === "dark") {
    document.documentElement.setAttribute("data-theme", "dark");
  } else {
    document.documentElement.removeAttribute("data-theme");
  }
  if (persist) persistUiState({ theme: uiTheme });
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

function applyReaderZoom(pct, persist = true) {
  readerZoom = Math.max(50, Math.min(200, Math.round((Number(pct) || 100) / 5) * 5));
  if (persist) persistUiState({ reader_zoom: readerZoom });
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
  if (savedFoldersWidth && savedFoldersWidth >= 150) {
    root.style.setProperty("--w-folders", `${Math.min(savedFoldersWidth, getMaxFoldersWidth())}px`);
  }
  if (savedListWidth && savedListWidth >= 280) {
    root.style.setProperty("--w-list", `${Math.min(savedListWidth, getMaxListWidth())}px`);
  }

  function wireSplitter(splitterId, paneId, cssVar, minW, getMaxW, uiStateField) {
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
        persistUiState({ [uiStateField]: finalW });
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onEnd);
      window.addEventListener("pointercancel", onEnd);
    });
  }

  wireSplitter("split-folders-list", "pane-folders", "--w-folders", 150, getMaxFoldersWidth, "folders_width");
  wireSplitter("split-list-reader", "pane-list", "--w-list", 280, getMaxListWidth, "list_width");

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
  if (checkedNids.size > 0) {
    for (const nid of checkedNids) {
      const row = activeMessages.find((r) => r.nid === nid);
      const rowSid = row?._store_id || row?.store_id;
      if (rowSid) return rowSid;
    }
    return activeStoreId || activeMsgStoreId;
  }
  return activeMsgStoreId || activeStoreId;
}

function getEffectiveTargetsByStore() {
  const byStore = new Map();
  if (checkedNids.size > 0) {
    for (const nid of checkedNids) {
      const row = activeMessages.find((r) => r.nid === nid);
      const sid = row?._store_id || row?.store_id || activeStoreId || activeMsgStoreId;
      if (!sid) continue;
      if (!byStore.has(sid)) byStore.set(sid, []);
      byStore.get(sid).push(nid);
    }
    return byStore;
  }
  if (activeMsgNid !== null) {
    const sid = activeMsgStoreId || activeStoreId;
    if (sid) byStore.set(sid, [activeMsgNid]);
  }
  return byStore;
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
  document.getElementById("sort-menu-arrow").textContent = sortDir === "asc" ? "â†‘" : "â†“";

  document.querySelectorAll(".msg-col-btn[data-col-sort]").forEach((btn) => {
    const field = btn.dataset.colSort;
    const isSorted = field === sortField;
    btn.classList.toggle("sorted", isSorted);
    const ind = btn.querySelector(".col-sort-ind");
    if (ind) ind.textContent = isSorted ? (sortDir === "asc" ? "â†‘" : "â†“") : "";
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
  persistUiState({ sort_field: sortField, sort_dir: sortDir });
  syncSortUI();
  renderMessageList();
}

// Filtering, sorting, date groups, list dates, sizes, and "In Folder" text are computed
// directly on the Rust-cached active message list (zero row round-trip over IPC).
let arrangedRows = []; // activeMessages rows that are shown, in display order
let arrangedMeta = new Map(); // row object -> { date_text, location, size_text }
let arrangeSeq = 0;

function currentArrangeOpts() {
  return { sort_field: sortField, sort_dir: sortDir, filter: listFilter, group_by_date: groupByDate };
}

function getFilteredAndSortedMessages() {
  return arrangedRows;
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
  const neighbor = removedActive ? await computeNeighborAfterRemoval(nids, srcStoreId) : null;
  const verb = isCopy ? "Copying" : "Moving";
  setStatus(`${verb} ${nids.length} message${nids.length === 1 ? "" : "s"} to ${destName || "folder"}â€¦`);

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
      ? `Items: ${rowEls.length} Â· ${checkedNids.size} selected`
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
          <button id="btn-empty-file-dyn" class="btn">Add Account / Open PSTâ€¦</button>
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
    rootRow.title = `${store.display_name} â€” click to select; click arrow to expand/collapse`;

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
      btnClose.textContent = "âœ•";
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
          ? `Selected "${store.display_name}" â€” click Folder â†’ New Folder (or right-click) to create a top-level folder.`
          : `Selected "${store.display_name}" (read-only â€” enable editing in Account Settings â†’ Data Files to create folders).`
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
          label: "New Top-Level Folderâ€¦",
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
        row.title = `${f.name} â€” drag to reorder sibling folders, or drop messages here`;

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
              label: "New Subfolderâ€¦",
              disabled: !store.writable,
              onClick: () => promptCreateFolder(store.store_id, f.nid),
            },
            {
              label: "Rename Folderâ€¦",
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
              label: `Empty "${f.name}"â€¦`,
              disabled: !store.writable,
              danger: true,
              onClick: () => confirmEmptyDeletedItems(store.store_id, f.nid, f.name),
            });
          }
          items.push({ sep: true });
          items.push({
            label: "Propertiesâ€¦",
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

function activeFolderJunkRole() {
  return activeFolderJunkRoleVal;
}

async function maybeRunAutoSpamCheck(storeId, folderNid, folderName, force = false) {
  const role = activeFolderJunkRole();
  if (!role) return;
  const store = getStoreById(storeId);
  if (!store || store.kind !== "account") return;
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
    const res = await invoke("get_arranged_messages", {
      storeId,
      folderNid,
      folderName: activeFolderName || null,
      opts: currentArrangeOpts(),
    });
    activeFolderJunkRoleVal = res.junk_role || null;
    activeMessages = (res.rows || []).map((r) => ({ ...r, _store_id: r.store_id || storeId }));
    renderMessageList(res.arranged);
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

async function renderMessageList(preArranged = null) {
  const seq = ++arrangeSeq;
  const source = activeMessages;
  let arranged = preArranged;
  if (!arranged) {
    if (source.length === 0) {
      arranged = { items: [], groups: [] };
    } else {
      try {
        arranged = await invoke("rearrange_active_messages", { opts: currentArrangeOpts() });
      } catch (err) {
        log(`Arranging the message list failed: ${err}`, "err");
        arranged = { items: source.map((_, i) => ({ i, date_text: "", location: "", size_text: "" })), groups: [] };
      }
    }
  }
  if (seq !== arrangeSeq) return; // a newer render has started; let it draw
  arrangedRows = arranged.items.map((it) => source[it.i]).filter(Boolean);
  arrangedMeta = new Map(arranged.items.filter((it) => source[it.i]).map((it) => [source[it.i], it]));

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
      ? `Items: ${rows.length} Â· ${checkedNids.size} selected`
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
      hdr.innerHTML = `<span class="date-group-chevron">${isCollapsed ? "â€º" : "âŒ„"}</span><span>${bucket}</span><span class="date-group-count">(${items.length})</span>`;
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
      (row.has_attachments ? "ðŸ“Ž " : "") + (isFlagged ? "âš‘ " : "") + (row.sender || "(Unknown)");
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
    colIcons.textContent = `${row.has_attachments ? "ðŸ“Ž" : ""}${isFlagged ? "âš‘" : ""}`;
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
    colSize.textContent = meta?.size_text ?? formatBytes(row.size);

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
        label: multi ? `Move (${targetNids.length}) to Folderâ€¦` : "Move to Folderâ€¦",
        disabled: !writable,
        onClick: () => openMoveCopyModal({ srcStoreId: rowStoreId, nids: targetNids, isCopy: false }),
      },
      {
        label: multi ? `Copy (${targetNids.length}) to Folderâ€¦` : "Copy to Folderâ€¦",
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
        label: "Junk: Not Junk (Move to Inbox)â€¦",
        disabled: !writable,
        onClick: () => performNotJunkAction(rowStoreId, targetNids),
      },
      {
        label: "Junk: Junk E-mail Optionsâ€¦",
        onClick: () => openJunkOptionsModal(),
      },
      { sep: true },
      {
        label: "Export as EMLâ€¦",
        disabled: multi,
        onClick: () => exportMessageAsEml(rowStoreId, row.nid, row.subject),
      },
      {
        label: "Message Propertiesâ€¦",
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
      invoke("update_cached_message_state", { storeId: prevSid, msgNids: [prevNid], read: true, flag: null }).catch(() => {});
      const prevEl = elMsgList.querySelector(`.msg-row[data-msg-nid="${prevNid}"]`);
      if (prevEl) prevEl.classList.remove("unread");
      invoke("set_message_state", { storeId: prevSid, msgNids: [prevNid], read: true, flag: null })
        .then(() => refreshMountedStores(false))
        .catch(() => {});
    }
  }

  activeMsgNid = msgNid;
  activeMsgStoreId = sid;
  elMsgList.querySelectorAll(".msg-row.active").forEach((el) => el.classList.remove("active"));
  elMsgList.querySelectorAll(`.msg-row[data-msg-nid="${msgNid}"]`).forEach((el) => {
    if (el.dataset.storeId === (sid || "")) el.classList.add("active");
  });

  const seq = ++readSeq;

  try {
    const msg = await invoke("read_message", { storeId: sid, msgNid, loadExternal });
    if (seq !== readSeq) return; // superseded while reading: show the newer one
    activeRenderedMsg = msg;
    shownMsgNid = msgNid;
    shownMsgStoreId = sid;

    elReaderPlaceholder.classList.add("hidden");
    elReaderUtility.classList.remove("hidden");
    elReaderHeader.classList.remove("hidden");

    elHdrSubject.textContent = msg.subject || "(No subject)";
    elHdrFrom.textContent = msg.from_display || msg.sender_name || msg.sender_email || "(Unknown)";
    elHdrAvatar.textContent = msg.avatar_initials || "?";
    elHdrAvatar.style.background = msg.avatar_color || "#0078d4";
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
    elHdrDate.textContent = msg.formatted_date || msg.received_iso || msg.sent_iso || "";

    const isDraft = activeFolderName.toLowerCase() === "drafts";
    elBtnEditDraft.classList.toggle("hidden", !isDraft);

    const allAtts = msg.attachments || [];
    const attSizeTexts = msg.attachment_size_texts || [];
    const visibleAtts = allAtts
      .map((att, idx) => ({ att, sizeTxt: attSizeTexts[idx] ? ` (${attSizeTexts[idx]})` : "" }))
      .filter((x) => !x.att.hidden);
    if (visibleAtts.length > 0) {
      elHdrAtts.innerHTML = "";
      for (const { att, sizeTxt } of visibleAtts) {
        const chip = document.createElement("button");
        chip.type = "button";
        chip.className = "att-chip";
        chip.title = `${att.filename} â€” click to Save As or Open`;
        chip.textContent = `ðŸ“Ž ${att.filename}${sizeTxt} â–¾`;
        chip.addEventListener("click", (e) => {
          e.stopPropagation();
          openPopupMenu(chip, [
            { label: "Save Asâ€¦", onClick: () => saveAttachmentAs(sid, msgNid, att) },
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
        invoke("update_cached_message_state", { storeId: sid, msgNids: [msgNid], read: true, flag: null }).catch(() => {});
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
async function computeNeighborAfterRemoval(removedNids, storeId) {
  try {
    const res = await invoke("compute_neighbor_selection", {
      activeStoreId: activeMsgStoreId || activeStoreId || null,
      activeMsgNid: activeMsgNid ?? null,
      removedStoreId: storeId,
      removedNids,
    });
    return res ? { storeId: res.store_id, nid: res.nid } : null;
  } catch (_) {
    return null;
  }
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
      title: `Save Attachment â€” ${att.filename}`,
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
    td2.textContent = value || "â€”";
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
      ["To", p.to || "â€”"],
      ["Cc", p.cc || "â€”"],
      ["Received", p.received_iso ? formatReaderDate(p.received_iso) : "â€”"],
      ["Sent", p.sent_iso ? formatReaderDate(p.sent_iso) : "â€”"],
      ["Size", formatBytes(p.size) || `${p.size} B`],
      ["Importance", impMap[p.importance] || "Normal"],
      ["Message Class", p.message_class || "IPM.Note"],
      ["Internet ID", p.internet_message_id || "â€”"],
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
    elPropsTitle.textContent = `Folder Properties â€” ${p.name}`;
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
  const neighbor = removedActive ? await computeNeighborAfterRemoval(nids, sid) : null;
  try {
    const res = await invoke("delete_messages", { storeId: sid, msgNids: nids, permanent: false });
    log(res.message, res.ok ? "ok" : "warn");
    if (!res.ok) {
      setStatus(res.message || "Delete skipped.");
    }
    if (res.ok) {
      for (const nid of nids) {
        checkedNids.delete(nid);
        spamHitNids.delete(nid);
        spamHitReasons.delete(nid);
      }
      updateSpamInfoBar();
      await refreshStoresAndMessages();
      if (removedActive) {
        await selectNeighborOrClear(neighbor);
      }
    }
  } catch (e) {
    log(`Delete failed: ${e}`, "err");
    setStatus(`Delete failed: ${e}`);
  }
}

async function deleteSelectedMessages() {
  const byStore = getEffectiveTargetsByStore();
  for (const [sid, nids] of byStore.entries()) {
    await deleteMessagesFor(sid, nids);
  }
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
  const neighbor = removedActive ? await computeNeighborAfterRemoval(nids, sid) : null;
  try {
    const res = await invoke("move_messages", {
      storeId: sid,
      destStoreId: sid,
      msgNids: nids,
      destFolderNid: archiveFolder.nid,
    });
    log(`${res.message} â†’ Archive`, res.ok ? "ok" : "warn");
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
  const neighbor = removedActive ? await computeNeighborAfterRemoval(nids, sid) : null;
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
  setStatus("Scanning folder with 19-rule Hotmail Junk Cleanerâ€¦");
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
    const res = await invoke("search_arranged_messages", {
      query,
      storeId: scope === "folder" ? activeStoreId : null,
      folderNid: scope === "folder" ? activeFolderNid : null,
      searchBody: scope === "body",
      skipDeleted: false,
      opts: currentArrangeOpts(),
    });
    activeFolderJunkRoleVal = null;
    activeMessages = (res.rows || []).map((h) => ({
      ...h,
      _store_id: h.store_id,
    }));
    renderMessageList(res.arranged);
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
    elStatusSync.textContent = "âœ“ Ready";
    return;
  }
  const mode = active.writable ? "Writable" : "Read-Only";
  elBadgeStore.textContent = `${mountedStores.length} open Â· Active: ${active.display_name} (${mode})`;
  const av = document.getElementById("btn-avatar-accounts");
  if (av) {
    const acct = connectedAccounts.find((a) => a.id === active.account_id) || connectedAccounts[0];
    av.textContent = acct ? initialsFrom(acct.display_name, acct.email) : "O";
    av.title = acct ? `${acct.email} â€” Click for Account Settings` : "Account Settings & Backstage";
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
      title: "Add Outlook Data File (.pst / .ost) to Folder Tree â€” Read-Only",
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
    log("No cloud account connected yet. Sign in via File â†’ Account Information.", "warn");
    return;
  }

  let totalNew = 0;
  let totalUpdated = 0;
  let hadErr = false;

  for (let i = 0; i < targets.length; i++) {
    const acct = targets[i];
    elStatusSync.textContent = `âŸ³ Syncing ${acct.email}â€¦`;
    setStatus(`Syncing (${i + 1}/${targets.length}) ${acct.email}â€¦`);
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
  elStatusSync.textContent = hadErr ? `âš  Sync finished with warning Â· ${nowTime}` : `âœ“ Up to date Â· ${nowTime}`;
  setStatus(`Send/Receive complete (${targets.length} account(s): +${totalNew} new, ${totalUpdated} updated).`);
}

async function startOAuthSignIn(provider) {
  const hint = document.getElementById("signin-email-hint")?.value.trim() || null;
  setStatus(`Opening browser for ${provider} sign-inâ€¦`);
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
      `Microsoft OAuth: ${msReady ? "Configured âœ“" : "Not set"} Â· Google OAuth: ${ggReady ? "Configured âœ“" : "Not set"} (Override path: ${oauthStatus.config_path})`;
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
    btn.textContent = `ðŸ”” ${count} Reminder${count === 1 ? "" : "s"}`;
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
  setConnectedAccounts: (accts) => {
    connectedAccounts = accts || [];
  },
  getAppSettings: () => cachedAppSettings,
  setCachedAppSettings: (settings) => {
    cachedAppSettings = settings;
  },
  getDialogSnapshot: () => ({
    active_store_id: activeStoreId,
    active_folder_nid: activeFolderNid,
    active_folder_name: activeFolderName || "",
    active_msg_store_id: activeMsgStoreId,
    active_msg_nid: activeMsgNid,
    active_rendered_msg: activeRenderedMsg
      ? {
          subject: activeRenderedMsg.subject || "",
          attachments: (activeRenderedMsg.attachments || []).map((a) => ({
            index: a.index,
            filename: a.filename || "",
            size: a.size || 0,
            hidden: Boolean(a.hidden),
          })),
        }
      : null,
    connected_accounts: connectedAccounts || [],
    mounted_stores: mountedStores || [],
    ui_theme: uiTheme || "light",
    cached_env_info: cachedEnvInfo
      ? {
          app_version: String(cachedEnvInfo.app_version || ""),
          build_revision: String(cachedEnvInfo.build_revision || ""),
          build_timestamp: String(cachedEnvInfo.build_timestamp || ""),
          openpst_version: String(cachedEnvInfo.openpst_version || ""),
          os: String(cachedEnvInfo.os || ""),
          arch: String(cachedEnvInfo.arch || ""),
          xdg_session_type: String(cachedEnvInfo.xdg_session_type || ""),
        }
      : null,
    cached_app_settings: cachedAppSettings || null,
  }),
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
  openPopupMenu,
  executeMessageTransfer,
  refreshMountedStores,
  refreshStoresAndMessages,
  refreshAccountsView,
  maybeRunAutoSpamCheck,
  closeBackstage,
  openBackstage,
  switchBackstageSection,
  triggerAccountSync,
  startOAuthSignIn,
  openReadOnlyPst,
  uncollapseStore: (storeId) => {
    collapsedStores.delete(storeId);
    saveCollapsedStores();
  },
  clearActiveStoreIfMatches: (storeId) => {
    if (activeStoreId === storeId) {
      activeStoreId = null;
      activeFolderNid = null;
      activeMessages = [];
      clearReadingPane();
    }
  },
  runVerifyPst,
  saveAttachmentAs,
  openAttachmentFile,
  exportMessageAsEml,
  openMessagePopout,
  applyTheme,
  openAboutModal,
  applyRuntimeOptions,
  openMessage,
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
    { label: "New Folderâ€¦", onClick: () => promptCreateFolder(activeStoreId, null) },
    { sep: true },
    { label: "Add PST / OST File to Tree (Read-Only)â€¦", onClick: openReadOnlyPst },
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
      label: "Not Junk (Move to Inbox)â€¦",
      disabled: !hasMsg,
      onClick: () => performNotJunkAction(sid, nids),
    },
    { sep: true },
    {
      label: "Clean Junk Folder Nowâ€¦",
      onClick: () => openCleanJunkModal(activeStoreId),
    },
    {
      label: "Junk E-mail Optionsâ€¦",
      onClick: () => openJunkOptionsModal(),
    },
    {
      label: "Junk Cleaner & 19 Rules Settingsâ€¦",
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
      label: "Other Folderâ€¦ (Move Items)",
      right: "Ctrl+Shift+V",
      disabled: !srcStore?.writable,
      onClick: () => openMoveCopyModal({ srcStoreId: srcSid, nids, isCopy: false }),
    },
    {
      label: "Copy to Folderâ€¦",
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
      `"${store.display_name}" is read-only. Enable editing in Account Settings â†’ Data Files â†’ Settings first.`,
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
  setStatus(`Emptying "${folderName}"â€¦`);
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
  setStatus(`Verifying PST integrity for ${store?.display_name || "active store"}â€¦`);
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
      elPropsTitle.textContent = `PST Integrity Report â€” ${store?.display_name || "PST"}`;
      renderPropsRows([
        ["Status", ok ? "âœ“ Healthy (0 problems found)" : `âš  ${checkProblems + verifyCrc + verifyProblems} issue(s) detected${fmapNote}`],
        ["File", store?.path || "â€”"],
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
  persistUiState({ list_density: listDensity });
  syncSortUI();
  renderMessageList();
});
document.getElementById("rib-density-compact").addEventListener("click", () => {
  listDensity = "compact";
  persistUiState({ list_density: listDensity });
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
  persistUiState({ sort_dir: sortDir });
  syncSortUI();
  renderMessageList();
});
document.getElementById("rib-group-date").addEventListener("click", () => {
  groupByDate = !groupByDate;
  persistUiState({ group_by_date: groupByDate });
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
      label: isShown ? "âœ“ Right (Show)" : "Right (Show)",
      onClick: () => {
        pane.classList.remove("hidden");
        spl.classList.remove("hidden");
        document.getElementById("rib-toggle-reader").classList.add("active-toggle");
      },
    },
    {
      label: !isShown ? "âœ“ Off (Hide)" : "Off (Hide)",
      onClick: () => {
        pane.classList.add("hidden");
        spl.classList.add("hidden");
        document.getElementById("rib-toggle-reader").classList.remove("active-toggle");
      },
    },
    { sep: true },
    {
      label: "Optionsâ€¦",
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
    document.getElementById("about-time").textContent = env.build_timestamp || "â€”";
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
    right: sortField === k ? (sortDir === "asc" ? "â†‘" : "â†“") : "",
    onClick: () => setSort(k),
  }));
  items.push({ sep: true });
  items.push({
    label: groupByDate ? "âœ“ Show in Date Groups" : "Show in Date Groups",
    onClick: () => {
      groupByDate = !groupByDate;
      persistUiState({ group_by_date: groupByDate });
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
document.getElementById("btn-spam-delete").addEventListener("click", async (e) => {
  const btn = e.currentTarget;
  const nids = checkedNids.size > 0 ? Array.from(checkedNids) : Array.from(spamHitNids);
  if (nids.length === 0 || !activeStoreId) return;
  btn.disabled = true;
  try {
    await deleteMessagesFor(activeStoreId, nids);
  } finally {
    btn.disabled = false;
  }
});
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
      label: role === "junk" ? "Clean Junk Folder Nowâ€¦" : "Junk & Inbox Cleaner Rulesâ€¦",
      onClick: () => (role === "junk" ? openCleanJunkModal(activeStoreId) : openBackstage("security")),
    },
    {
      label: "Junk E-mail Optionsâ€¦",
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
          log("Turned off automatic Inbox Spam Check (re-enable anytime under File â†’ Junk & Security).", "warn");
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
  elBtnLoadMore.textContent = "Loadingâ€¦";
  setStatus("Fetching older messages from serverâ€¦");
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
    { label: "Export as EMLâ€¦", onClick: () => exportMessageAsEml(activeMsgStoreId, activeMsgNid, activeRenderedMsg?.subject) },
    { label: "Message Propertiesâ€¦", onClick: () => showMessageProperties(activeMsgStoreId, activeMsgNid) },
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
    const isModalOpen = (id) => {
      const m = document.getElementById(id);
      return Boolean(m && !m.classList.contains("hidden"));
    };
    if (isModalOpen("signatures-modal")) {
      closeSignaturesModal();
      return;
    }
    if (isModalOpen("editor-options-modal")) {
      closeEditorOptionsModal();
      return;
    }
    if (isModalOpen("reading-pane-options-modal")) {
      closeReadingPaneOptionsModal();
      return;
    }
    if (isModalOpen("outlook-options-modal")) {
      closeOutlookOptionsModal();
      return;
    }
    if (isModalOpen("datafile-settings-modal")) {
      closeDataFileSettingsModal();
      return;
    }
    if (isModalOpen("account-settings-modal")) {
      closeAccountSettingsModal();
      return;
    }
    if (isModalOpen("junk-options-modal")) {
      closeJunkOptionsModal();
      return;
    }
    if (isModalOpen("clean-junk-modal")) {
      closeCleanJunkModal();
      return;
    }
    if (elPropsModal && !elPropsModal.classList.contains("hidden")) {
      closePropsModal();
      return;
    }
    if (isModalOpen("move-copy-modal")) {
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
      if (txt.startsWith("âœ“")) {
        const nowTime = new Date().toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
        elStatusSync.textContent = `${txt} Â· ${nowTime}`;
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
  try {
    const ui = await invoke("get_ui_state");
    if (ui) {
      uiTheme = ui.theme || "light";
      listDensity = ui.list_density || "grid";
      sortField = ui.sort_field || "date";
      sortDir = ui.sort_dir || "desc";
      groupByDate = ui.group_by_date !== false;
      readerZoom = Number(ui.reader_zoom) || 100;
      savedFoldersWidth = ui.folders_width || null;
      savedListWidth = ui.list_width || null;
      collapsedStores.clear();
      for (const s of ui.collapsed_stores || []) collapsedStores.add(s);
      collapsedFolders.clear();
      for (const f of ui.collapsed_folders || []) collapsedFolders.add(f);
    }
  } catch (_) {}

  applyTheme(uiTheme, false);
  applyReaderZoom(readerZoom, false);
  initResizablePanes();
  syncSortUI();
  syncFilterTabsUI();

  try {
    const env = await invoke("get_env_info");
    cachedEnvInfo = env;
    elBadgeEnv.textContent = `v${env.app_version} (Rev ${env.build_revision}) Â· ${env.os}/${env.arch} Â· openpst-rs ${env.openpst_version} Â· ${env.xdg_session_type || "native"}`;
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

// ==================== DIALOGS & BACKSTAGE (DELEGATED TO RUST-WASM oo-ui-wasm) ====================
function resetModalPosition(backdropEl) { window.OOMainDialogs?.resetModalPosition(backdropEl); }
function openJunkOptionsModal(initialTab = "options") { window.OOMainDialogs?.openJunkOptionsModal(initialTab); }
function closeJunkOptionsModal() { window.OOMainDialogs?.closeJunkOptionsModal(); }
function openCleanJunkModal(storeId = null) { window.OOMainDialogs?.openCleanJunkModal(storeId); }
function closeCleanJunkModal() { window.OOMainDialogs?.closeCleanJunkModal(); }
function refreshJunkSecurityView() { window.OOMainDialogs?.refreshJunkSecurityView(); }
function refreshBackstageInfoHeader() { window.OOMainDialogs?.refreshBackstageInfoHeader(); }
function refreshBackstageMessagePages() { window.OOMainDialogs?.refreshBackstageMessagePages(); }
function refreshOfficeAccountPage() { window.OOMainDialogs?.refreshOfficeAccountPage(); }
function openAccountSettingsModal(initialTab = "email") { window.OOMainDialogs?.openAccountSettingsModal(initialTab); }
function closeAccountSettingsModal() { window.OOMainDialogs?.closeAccountSettingsModal(); }
function closeDataFileSettingsModal() { window.OOMainDialogs?.closeDataFileSettingsModal(); }
function openOutlookOptionsModal(initialCategory = "general") { window.OOMainDialogs?.openOutlookOptionsModal(initialCategory); }
function closeOutlookOptionsModal() { window.OOMainDialogs?.closeOutlookOptionsModal(); }
function openReadingPaneOptionsModal(standalone = false) { window.OOMainDialogs?.openReadingPaneOptionsModal(Boolean(standalone)); }
function closeReadingPaneOptionsModal() { window.OOMainDialogs?.closeReadingPaneOptionsModal(); }
function closeEditorOptionsModal() { window.OOMainDialogs?.closeEditorOptionsModal(); }
function closeSignaturesModal() { window.OOMainDialogs?.closeSignaturesModal(); }
function openMoveCopyModal(opts) { window.OOMainDialogs?.openMoveCopyModal(opts); }
function closeMoveCopyModal() { window.OOMainDialogs?.closeMoveCopyModal(); }

bootApp();
