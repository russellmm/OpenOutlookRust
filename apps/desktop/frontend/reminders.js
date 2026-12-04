const { invoke } = window.__TAURI__.core;

if (localStorage.getItem("oo.theme") === "dark") {
  document.documentElement.setAttribute("data-theme", "dark");
}

const elSubject = document.getElementById("rem-subject");
const elWhen = document.getElementById("rem-when");
const elWhere = document.getElementById("rem-where");
const elList = document.getElementById("rem-list");
const elSnoozeSelect = document.getElementById("rem-snooze-select");
const btnDismissAll = document.getElementById("btn-rem-dismiss-all");
const btnOpen = document.getElementById("btn-rem-open");
const btnDismiss = document.getElementById("btn-rem-dismiss");
const btnSnooze = document.getElementById("btn-rem-snooze");

let reminders = [];
let selectedKeys = new Set();

function itemKey(r) {
  return `${r.account_id}|${r.event_id}|${r.event_start_unix}`;
}

function escapeHtml(s) {
  return String(s || "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

function formatDueIn(startUnix) {
  const diffSec = startUnix - Math.floor(Date.now() / 1000);
  const absMin = Math.round(Math.abs(diffSec) / 60);
  if (absMin < 1) return "Now";
  const formatDur = (m) => {
    if (m < 60) return `${m} minute${m === 1 ? "" : "s"}`;
    const hrs = Math.round(m / 60);
    if (hrs < 48) return `${hrs} hour${hrs === 1 ? "" : "s"}`;
    const days = Math.round(hrs / 24);
    if (days < 14) return `${days} day${days === 1 ? "" : "s"}`;
    const wks = Math.round(days / 7);
    return `${wks} week${wks === 1 ? "" : "s"}`;
  };
  return diffSec < 0 ? `${formatDur(absMin)} overdue` : `In ${formatDur(absMin)}`;
}

function formatDateTimeRange(startIso, endIso) {
  try {
    const s = new Date(startIso);
    const e = new Date(endIso);
    if (Number.isNaN(s.getTime())) return startIso || "";
    const datePart = s.toLocaleDateString(undefined, {
      weekday: "short",
      month: "short",
      day: "numeric",
      year: "numeric",
    });
    const startTime = s.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
    if (!Number.isNaN(e.getTime())) {
      const endTime = e.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
      return `${datePart}  ${startTime} – ${endTime}`;
    }
    return `${datePart}  ${startTime}`;
  } catch (_) {
    return startIso || "";
  }
}

function getSelectedItems() {
  return reminders.filter((r) => selectedKeys.has(itemKey(r)));
}

function updateSelectionHeader() {
  const chosen = getSelectedItems();
  const primary = chosen[0] || null;
  document.title =
    reminders.length === 0
      ? "Reminders — OpenOutlook"
      : reminders.length === 1
        ? "1 Reminder — OpenOutlook"
        : `${reminders.length} Reminders — OpenOutlook`;

  if (!primary) {
    elSubject.textContent = reminders.length === 0 ? "No active reminders" : "Select a reminder";
    elWhen.textContent = "";
    elWhere.textContent = "";
  } else {
    elSubject.textContent = primary.subject || "(No subject)";
    elWhen.textContent = `Start: ${formatDateTimeRange(primary.event_start_iso, primary.event_end_iso)}`;
    elWhere.textContent = primary.location ? `Location: ${primary.location}` : primary.account_email || "";
  }

  const hasSel = chosen.length > 0;
  btnDismiss.disabled = !hasSel;
  btnSnooze.disabled = !hasSel;
  btnOpen.disabled = !primary;
  btnDismissAll.disabled = reminders.length === 0;
}

function renderList() {
  const validKeys = new Set(reminders.map(itemKey));
  for (const k of Array.from(selectedKeys)) {
    if (!validKeys.has(k)) selectedKeys.delete(k);
  }
  if (selectedKeys.size === 0 && reminders.length > 0) {
    selectedKeys.add(itemKey(reminders[0]));
  }

  elList.innerHTML = "";
  if (reminders.length === 0) {
    elList.innerHTML = '<div class="rem-empty">All caught up — no due reminders.</div>';
    updateSelectionHeader();
    return;
  }

  for (const r of reminders) {
    const key = itemKey(r);
    const overdue = r.event_start_unix < Math.floor(Date.now() / 1000);
    const row = document.createElement("div");
    row.className = `rem-row${selectedKeys.has(key) ? " selected" : ""}`;
    row.innerHTML = `
      <span class="rem-row-subj">📅 ${escapeHtml(r.subject || "(No subject)")}</span>
      <span class="rem-row-due${overdue ? " overdue" : ""}">${escapeHtml(formatDueIn(r.event_start_unix))}</span>
    `;
    row.addEventListener("click", (e) => {
      if (e.ctrlKey || e.metaKey) {
        if (selectedKeys.has(key)) selectedKeys.delete(key);
        else selectedKeys.add(key);
      } else {
        selectedKeys.clear();
        selectedKeys.add(key);
      }
      renderList();
    });
    row.addEventListener("dblclick", () => openItem(r));
    elList.appendChild(row);
  }
  updateSelectionHeader();
}

async function openItem(item) {
  if (!item) return;
  try {
    await invoke("focus_calendar_date", { dateIso: item.event_start_iso });
  } catch (_) {}
}

function toTargets(list) {
  return list.map((r) => ({
    account_id: r.account_id,
    event_id: r.event_id,
    event_start_unix: r.event_start_unix,
  }));
}

btnOpen.addEventListener("click", () => {
  const primary = getSelectedItems()[0];
  if (primary) openItem(primary);
});

btnDismiss.addEventListener("click", async () => {
  const chosen = getSelectedItems();
  if (chosen.length === 0) return;
  btnDismiss.disabled = true;
  try {
    reminders = await invoke("dismiss_reminders", { targets: toTargets(chosen) });
    renderList();
  } catch (_) {
    updateSelectionHeader();
  }
});

btnDismissAll.addEventListener("click", async () => {
  if (reminders.length === 0) return;
  if (
    reminders.length > 1 &&
    !window.confirm(`Dismiss all ${reminders.length} reminders?`)
  ) {
    return;
  }
  btnDismissAll.disabled = true;
  try {
    reminders = await invoke("dismiss_reminders", { targets: toTargets(reminders) });
    renderList();
  } catch (_) {
    updateSelectionHeader();
  }
});

btnSnooze.addEventListener("click", async () => {
  const chosen = getSelectedItems();
  if (chosen.length === 0) return;
  const mins = Number(elSnoozeSelect.value || 15);
  btnSnooze.disabled = true;
  try {
    reminders = await invoke("snooze_reminders", {
      targets: toTargets(chosen),
      snoozeMinutes: mins,
    });
    renderList();
  } catch (_) {
    updateSelectionHeader();
  }
});

async function loadReminders() {
  try {
    reminders = (await invoke("get_reminders")) || [];
    renderList();
  } catch (_) {}
}

(async () => {
  await loadReminders();
  try {
    const listen = window.__TAURI__?.event?.listen;
    if (typeof listen === "function") {
      await listen("reminders-updated", (ev) => {
        if (Array.isArray(ev.payload)) {
          reminders = ev.payload;
          renderList();
        } else {
          loadReminders();
        }
      });
    }
  } catch (_) {}
  setInterval(() => {
    if (reminders.length > 0) renderList();
  }, 60_000);
})();
