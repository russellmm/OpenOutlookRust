const { invoke } = window.__TAURI__.core;

function applyWindowTheme(theme) {
  if (theme === "dark") document.documentElement.setAttribute("data-theme", "dark");
  else document.documentElement.removeAttribute("data-theme");
}
invoke("get_ui_state").then((st) => applyWindowTheme(st?.theme)).catch(() => {});
window.__TAURI__?.event?.listen?.("ui-state-updated", (ev) => applyWindowTheme(ev.payload?.theme));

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

function escapeHtml(s) {
  return String(s || "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

function getSelectedItems() {
  return reminders.filter((r) => selectedKeys.has(r.key));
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
    elWhen.textContent = `Start: ${primary.date_range_text || primary.event_start_iso || ""}`;
    elWhere.textContent = primary.location ? `Location: ${primary.location}` : primary.account_email || "";
  }

  const hasSel = chosen.length > 0;
  btnDismiss.disabled = !hasSel;
  btnSnooze.disabled = !hasSel;
  btnOpen.disabled = !primary;
  btnDismissAll.disabled = reminders.length === 0;
}

function renderList() {
  const validKeys = new Set(reminders.map((r) => r.key));
  for (const k of Array.from(selectedKeys)) {
    if (!validKeys.has(k)) selectedKeys.delete(k);
  }
  if (selectedKeys.size === 0 && reminders.length > 0) {
    selectedKeys.add(reminders[0].key);
  }

  elList.innerHTML = "";
  if (reminders.length === 0) {
    elList.innerHTML = '<div class="rem-empty">All caught up — no due reminders.</div>';
    updateSelectionHeader();
    return;
  }

  for (const r of reminders) {
    const key = r.key;
    const row = document.createElement("div");
    row.className = `rem-row${selectedKeys.has(key) ? " selected" : ""}`;
    row.innerHTML = `
      <span class="rem-row-subj">📅 ${escapeHtml(r.subject || "(No subject)")}</span>
      <span class="rem-row-due${r.is_overdue ? " overdue" : ""}">${escapeHtml(r.due_in_text || "")}</span>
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
    await invoke("dismiss_reminders", { targets: toTargets(chosen) });
    await loadReminders();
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
    await invoke("dismiss_reminders", { targets: toTargets(reminders) });
    await loadReminders();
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
    await invoke("snooze_reminders", {
      targets: toTargets(chosen),
      snoozeMinutes: mins,
    });
    await loadReminders();
  } catch (_) {
    updateSelectionHeader();
  }
});

async function loadReminders() {
  try {
    reminders = (await invoke("get_reminders_view")) || [];
    renderList();
  } catch (_) {}
}

(async () => {
  await loadReminders();
  try {
    const listen = window.__TAURI__?.event?.listen;
    if (typeof listen === "function") {
      await listen("reminders-updated", () => {
        loadReminders();
      });
    }
  } catch (_) {}
  setInterval(() => {
    if (reminders.length > 0) loadReminders();
  }, 60_000);
})();
