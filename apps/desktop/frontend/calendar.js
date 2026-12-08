// Classic Microsoft Outlook Calendar workspace (Phase E — Rust view/layout engine backed)
(function initOutlookCalendar() {
  const OO = window.OO;
  if (!OO) return;

  const HOUR_HEIGHT = 48; // 48px per hour (24px per 30-min slot)
  const DAY_NAMES_FULL = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
  const DAY_LETTERS = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];
  const GRAPH_CAL_COLORS = {
    lightBlue: "#0078d4",
    lightGreen: "#107c10",
    lightOrange: "#ca5010",
    lightGray: "#605e5c",
    lightYellow: "#c19c00",
    lightTeal: "#038387",
    lightPink: "#c239b3",
    lightBrown: "#8e562e",
    lightRed: "#d13438",
    auto: "#0078d4",
  };

  // DOM refs
  const elMini1 = document.getElementById("cal-mini-1");
  const elMini2 = document.getElementById("cal-mini-2");
  const elAcctSelect = document.getElementById("cal-account-select");
  const elCalList = document.getElementById("cal-calendars-list");
  const elHeading = document.getElementById("cal-heading");
  const elSurface = document.getElementById("cal-surface");

  // Modal refs
  const elModal = document.getElementById("cal-editor-modal");
  const elModalTitle = document.getElementById("cal-ed-title");
  const elSubj = document.getElementById("cal-ed-subject");
  const elAttRow = document.getElementById("cal-ed-attendees-row");
  const elAtt = document.getElementById("cal-ed-attendees");
  const elLoc = document.getElementById("cal-ed-location");
  const elStartDate = document.getElementById("cal-ed-start-date");
  const elStartTime = document.getElementById("cal-ed-start-time");
  const elEndDate = document.getElementById("cal-ed-end-date");
  const elEndTime = document.getElementById("cal-ed-end-time");
  const elAllDay = document.getElementById("cal-ed-allday");
  const elReminder = document.getElementById("cal-ed-reminder");
  const elShowAs = document.getElementById("cal-ed-showas");
  const elNotes = document.getElementById("cal-ed-notes");
  const elErr = document.getElementById("cal-ed-error");
  const btnDelete = document.getElementById("btn-cal-ed-delete");
  const btnSave = document.getElementById("btn-cal-ed-save");

  // State (all date math, grids, overlap layout & ISO normalization live in Rust oo-domain::calendar_view)
  let viewMode = "month"; // "day" | "workweek" | "week" | "next7" | "month"
  let anchorDateKey = null; // "YYYY-MM-DD" (null => Rust local today)
  let miniBaseMonthKey = null; // "YYYY-MM-01"
  let lastView = null;
  let renderSeq = 0;
  let selectedAccountId = null;
  let calendars = [];
  let selectedCalendarId = null;
  let selectedCalendarColor = "#0078d4";
  let events = [];
  let isLoading = false;
  let editingEvent = null;
  let nowLineTimer = null;

  function escapeHtml(s) {
    return String(s || "")
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;");
  }

  function syncModeButtons() {
    document.querySelectorAll(".cal-mode-rib, .cal-view-pill").forEach((b) => {
      b.classList.toggle("active", b.dataset.calMode === viewMode);
    });
  }

  function renderMiniMonth(container, mini, showNav) {
    container.innerHTML = "";

    const hdr = document.createElement("div");
    hdr.className = "cal-mini-hdr";
    if (showNav) {
      const prevBtn = document.createElement("button");
      prevBtn.className = "cal-mini-nav";
      prevBtn.textContent = "‹";
      prevBtn.title = "Previous month";
      prevBtn.addEventListener("click", async () => {
        miniBaseMonthKey = await OO.invoke("shift_calendar_mini_month", {
          miniBaseMonth: miniBaseMonthKey,
          delta: -1,
        });
        await renderAll();
        refreshEvents();
      });
      hdr.appendChild(prevBtn);
    }
    const title = document.createElement("div");
    title.className = "cal-mini-title";
    title.textContent = mini.title;
    hdr.appendChild(title);
    if (showNav) {
      const nextBtn = document.createElement("button");
      nextBtn.className = "cal-mini-nav";
      nextBtn.textContent = "›";
      nextBtn.title = "Next month";
      nextBtn.addEventListener("click", async () => {
        miniBaseMonthKey = await OO.invoke("shift_calendar_mini_month", {
          miniBaseMonth: miniBaseMonthKey,
          delta: 1,
        });
        await renderAll();
        refreshEvents();
      });
      hdr.appendChild(nextBtn);
    }
    container.appendChild(hdr);

    const grid = document.createElement("div");
    grid.className = "cal-mini-grid";
    for (const dl of DAY_LETTERS) {
      const dow = document.createElement("div");
      dow.className = "cal-mini-dow";
      dow.textContent = dl;
      grid.appendChild(dow);
    }

    for (const c of mini.cells || []) {
      const cell = document.createElement("button");
      cell.type = "button";
      cell.className = "cal-mini-day";
      if (c.other_month) cell.classList.add("other-month");
      if (c.is_today) cell.classList.add("is-today");
      if (c.is_selected) cell.classList.add("is-selected");
      else if (c.in_range) cell.classList.add("in-range");
      if (c.has_events) cell.classList.add("has-events");
      cell.textContent = String(c.day_num);
      cell.addEventListener("click", async () => {
        anchorDateKey = c.date_key;
        await renderAll();
        refreshEvents();
      });
      grid.appendChild(cell);
    }
    container.appendChild(grid);
  }

  function renderMonthGrid(view) {
    const wrap = document.createElement("div");
    wrap.className = "cal-month-wrap";

    const hdrRow = document.createElement("div");
    hdrRow.className = "cal-month-weekdays";
    for (const name of DAY_NAMES_FULL) {
      const c = document.createElement("div");
      c.className = "cal-month-wd";
      c.textContent = name;
      hdrRow.appendChild(c);
    }
    wrap.appendChild(hdrRow);

    const grid = document.createElement("div");
    grid.className = "cal-month-grid";
    grid.style.gridTemplateRows = `repeat(${view.month_weeks}, minmax(0, 1fr))`;

    for (const d of view.month_cells || []) {
      const cell = document.createElement("div");
      cell.className = "cal-month-cell";
      if (d.other_month) cell.classList.add("other-month");
      if (d.is_today) cell.classList.add("is-today");
      if (d.is_selected) cell.classList.add("is-selected");
      if (d.is_weekend) cell.classList.add("is-weekend");

      const numRow = document.createElement("div");
      numRow.className = "cal-month-day-row";
      const badge = document.createElement("span");
      badge.className = "cal-month-day-num";
      badge.textContent = d.day_label;
      numRow.appendChild(badge);
      cell.appendChild(numRow);

      const list = document.createElement("div");
      list.className = "cal-month-events";
      for (const pillData of d.visible_events || []) {
        const ev = events[pillData.event_index];
        const pill = document.createElement("button");
        pill.type = "button";
        pill.className = `cal-month-pill ${pillData.show_as_class}${pillData.is_all_day ? " all-day" : ""}`;
        pill.style.setProperty("--cal-accent", selectedCalendarColor);
        const timeStr = pillData.time_text
          ? `<span class="cal-pill-time">${escapeHtml(pillData.time_text)}</span> `
          : "";
        pill.innerHTML = `${timeStr}<span class="cal-pill-subj">${escapeHtml(pillData.subject)}</span>`;
        pill.title = pillData.tooltip;
        pill.addEventListener("click", (e) => {
          e.stopPropagation();
          if (ev) openEditorForEvent(ev);
        });
        list.appendChild(pill);
      }
      if (d.overflow_count > 0) {
        const more = document.createElement("button");
        more.type = "button";
        more.className = "cal-month-more";
        more.textContent = `+${d.overflow_count} more`;
        more.addEventListener("click", (e) => {
          e.stopPropagation();
          anchorDateKey = d.date_key;
          setViewMode("day");
        });
        list.appendChild(more);
      }
      cell.appendChild(list);

      cell.addEventListener("click", () => {
        anchorDateKey = d.date_key;
        renderAll();
      });
      cell.addEventListener("dblclick", () => {
        openNewEditor({ dateKey: d.date_key, startTime: "09:00", endTime: "10:00", isMeeting: false });
      });

      grid.appendChild(cell);
    }

    wrap.appendChild(grid);
    elSurface.innerHTML = "";
    elSurface.appendChild(wrap);
  }

  function renderTimedGrid(view) {
    const cols = view.timed_columns || [];
    const workStart = view.work_start_min ?? 8 * 60;
    const workEnd = view.work_end_min ?? 17 * 60;

    const wrap = document.createElement("div");
    wrap.className = "cal-timed-wrap";

    // Sticky day column headers
    const hdr = document.createElement("div");
    hdr.className = "cal-timed-header";
    hdr.style.gridTemplateColumns = `58px repeat(${cols.length}, minmax(0, 1fr))`;

    const gutterHdr = document.createElement("div");
    gutterHdr.className = "cal-time-gutter-hdr";
    hdr.appendChild(gutterHdr);

    for (const d of cols) {
      const col = document.createElement("div");
      col.className = `cal-day-hdr${d.is_today ? " is-today" : ""}`;
      col.innerHTML = `<span class="cal-day-hdr-dow">${d.dow_short}</span><span class="cal-day-hdr-num">${d.day_num}</span>`;
      col.addEventListener("click", () => {
        anchorDateKey = d.date_key;
        if (viewMode !== "day") setViewMode("day");
      });
      hdr.appendChild(col);
    }
    wrap.appendChild(hdr);

    // All-day strip
    const allDayRow = document.createElement("div");
    allDayRow.className = "cal-allday-row";
    allDayRow.style.gridTemplateColumns = `58px repeat(${cols.length}, minmax(0, 1fr))`;

    const adLabel = document.createElement("div");
    adLabel.className = "cal-allday-gutter";
    adLabel.textContent = "All day";
    allDayRow.appendChild(adLabel);

    for (const d of cols) {
      const adCell = document.createElement("div");
      adCell.className = "cal-allday-cell";
      for (const pillData of d.all_day_events || []) {
        const ev = events[pillData.event_index];
        const pill = document.createElement("button");
        pill.type = "button";
        pill.className = `cal-month-pill all-day ${pillData.show_as_class}`;
        pill.style.setProperty("--cal-accent", selectedCalendarColor);
        pill.textContent = pillData.subject;
        pill.addEventListener("click", (e) => {
          e.stopPropagation();
          if (ev) openEditorForEvent(ev);
        });
        adCell.appendChild(pill);
      }
      adCell.addEventListener("dblclick", () => {
        openNewEditor({ dateKey: d.date_key, allDay: true, isMeeting: false });
      });
      allDayRow.appendChild(adCell);
    }
    wrap.appendChild(allDayRow);

    // Scrollable 24-hour body
    const scroller = document.createElement("div");
    scroller.className = "cal-timed-scroll";

    const bodyGrid = document.createElement("div");
    bodyGrid.className = "cal-timed-body";
    bodyGrid.style.gridTemplateColumns = `58px repeat(${cols.length}, minmax(0, 1fr))`;
    bodyGrid.style.height = `${24 * HOUR_HEIGHT}px`;

    // Left hourly gutter
    const gutter = document.createElement("div");
    gutter.className = "cal-time-gutter";
    for (let h = 0; h < 24; h++) {
      const lbl = document.createElement("div");
      lbl.className = "cal-hour-label";
      lbl.style.height = `${HOUR_HEIGHT}px`;
      if (h > 0) {
        const suffix = h >= 12 ? "PM" : "AM";
        const h12 = h % 12 || 12;
        lbl.innerHTML = `<span>${h12} ${suffix}</span>`;
      }
      gutter.appendChild(lbl);
    }
    bodyGrid.appendChild(gutter);

    // Day columns
    for (const d of cols) {
      const col = document.createElement("div");
      col.className = `cal-day-col${d.is_today ? " is-today" : ""}`;

      for (let slot = 0; slot < 48; slot++) {
        const slotMin = slot * 30;
        const isWork = !d.is_weekend && slotMin >= workStart && slotMin < workEnd;
        const slotEl = document.createElement("div");
        slotEl.className = `cal-half-slot${slot % 2 === 0 ? " hour-start" : " half-start"}${isWork ? " work-hour" : " off-hour"}`;
        slotEl.style.height = `${HOUR_HEIGHT / 2}px`;
        slotEl.addEventListener("dblclick", () => {
          const sh = String(Math.floor(slotMin / 60)).padStart(2, "0");
          const sm = String(slotMin % 60).padStart(2, "0");
          const endMin = Math.min(23 * 60 + 59, slotMin + 30);
          const eh = String(Math.floor(endMin / 60)).padStart(2, "0");
          const em = String(endMin % 60).padStart(2, "0");
          openNewEditor({ dateKey: d.date_key, startTime: `${sh}:${sm}`, endTime: `${eh}:${em}`, isMeeting: false });
        });
        col.appendChild(slotEl);
      }

      // Positioned timed events laid out by Rust
      for (const item of d.timed_events || []) {
        const ev = events[item.event_index];
        const block = document.createElement("button");
        block.type = "button";
        block.className = `cal-timed-event ${item.show_as_class}`;
        block.style.setProperty("--cal-accent", selectedCalendarColor);
        const topPx = (item.start_min / 60) * HOUR_HEIGHT;
        const heightPx = Math.max(20, ((item.end_min - item.start_min) / 60) * HOUR_HEIGHT - 2);
        const widthPct = 100 / item.total_cols;
        const leftPct = item.col * widthPct;
        block.style.top = `${topPx}px`;
        block.style.height = `${heightPx}px`;
        block.style.left = `calc(${leftPct}% + 2px)`;
        block.style.width = `calc(${widthPct}% - 5px)`;
        block.innerHTML = `
          <div class="cal-ev-title">${escapeHtml(item.subject)}</div>
          ${heightPx >= 34 && item.time_text ? `<div class="cal-ev-meta">${escapeHtml(item.time_text)}</div>` : ""}
          ${heightPx >= 50 && item.location ? `<div class="cal-ev-meta">${escapeHtml(item.location)}</div>` : ""}
        `;
        block.title = item.tooltip;
        block.addEventListener("click", (evClick) => {
          evClick.stopPropagation();
          if (ev) openEditorForEvent(ev);
        });
        col.appendChild(block);
      }

      if (d.is_today) {
        const now = new Date();
        const nowMin = now.getHours() * 60 + now.getMinutes();
        const line = document.createElement("div");
        line.className = "cal-now-line";
        line.dataset.nowLine = "1";
        line.style.top = `${(nowMin / 60) * HOUR_HEIGHT}px`;
        col.appendChild(line);
      }

      bodyGrid.appendChild(col);
    }

    scroller.appendChild(bodyGrid);
    wrap.appendChild(scroller);
    elSurface.innerHTML = "";
    elSurface.appendChild(wrap);

    const scrollTarget = Math.max(0, ((workStart - 30) / 60) * HOUR_HEIGHT);
    scroller.scrollTop = scrollTarget;
  }

  function updateNowLinePosition() {
    const line = elSurface.querySelector('[data-now-line="1"]');
    if (!line) return;
    const now = new Date();
    const nowMin = now.getHours() * 60 + now.getMinutes();
    line.style.top = `${(nowMin / 60) * HOUR_HEIGHT}px`;
  }

  async function renderAll() {
    syncModeButtons();
    const seq = ++renderSeq;
    let view;
    try {
      view = await OO.invoke("compute_calendar_view", {
        events,
        mode: viewMode,
        anchorDate: anchorDateKey,
        miniBaseMonth: miniBaseMonthKey,
      });
    } catch (e) {
      OO.log(`Calendar view computation failed: ${e}`, "err");
      return null;
    }
    if (seq !== renderSeq) return view;
    lastView = view;
    anchorDateKey = view.anchor_date;
    miniBaseMonthKey = view.mini_base_month;
    elHeading.textContent = view.heading;
    renderMiniMonth(elMini1, view.mini_months[0], true);
    renderMiniMonth(elMini2, view.mini_months[1], false);

    if (!selectedAccountId) {
      elSurface.innerHTML =
        '<div class="empty-state">Sign in to a Microsoft 365 / Outlook.com account in <strong>File → Account Information</strong> to view and manage your Calendar.</div>';
      return view;
    }
    if (viewMode === "month") {
      renderMonthGrid(view);
    } else {
      renderTimedGrid(view);
    }
    OO.setItemsStatus(`Events: ${view.events_count}`);
    return view;
  }

  async function setViewMode(mode) {
    viewMode = mode;
    if (mode !== "next7") {
      OO.invoke("update_ui_state", { patch: { calendar_mode: mode } }).catch(() => {});
    }
    await renderAll();
    refreshEvents();
  }

  async function stepRange(dir) {
    const stepped = await OO.invoke("step_calendar_view_dates", {
      mode: viewMode,
      anchorDate: anchorDateKey,
      miniBaseMonth: miniBaseMonthKey,
      dir,
    });
    anchorDateKey = stepped.anchor_date;
    miniBaseMonthKey = stepped.mini_base_month;
    await renderAll();
    refreshEvents();
  }

  async function goToday() {
    anchorDateKey = null;
    miniBaseMonthKey = null;
    await renderAll();
    refreshEvents();
  }

  function renderCalendarsList() {
    elCalList.innerHTML = "";
    if (!selectedAccountId) {
      elCalList.innerHTML = '<div class="cal-sidebar-empty">No Microsoft account connected.</div>';
      return;
    }
    if (calendars.length === 0) {
      elCalList.innerHTML = '<div class="cal-sidebar-empty">Calendar (Default)</div>';
      return;
    }
    for (const cal of calendars) {
      const btn = document.createElement("button");
      btn.type = "button";
      const isSelected =
        selectedCalendarId ? cal.calendar_id === selectedCalendarId : cal.is_default;
      btn.className = `cal-list-item${isSelected ? " active" : ""}`;
      const dotColor = GRAPH_CAL_COLORS[cal.color] || GRAPH_CAL_COLORS.auto;
      btn.innerHTML = `
        <span class="cal-list-check" style="background:${isSelected ? dotColor : "transparent"};border-color:${dotColor};">${isSelected ? "✓" : ""}</span>
        <span class="cal-list-name">${escapeHtml(cal.name || "Calendar")}</span>
      `;
      btn.addEventListener("click", () => {
        selectedCalendarId = cal.calendar_id;
        selectedCalendarColor = dotColor;
        renderCalendarsList();
        refreshEvents();
      });
      elCalList.appendChild(btn);
    }
  }

  function populateAccountDropdown() {
    const msAccounts = (OO.getConnectedAccounts() || []).filter((a) => a.provider === "microsoft");
    elAcctSelect.innerHTML = "";
    if (msAccounts.length === 0) {
      selectedAccountId = null;
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = "No Microsoft account";
      elAcctSelect.appendChild(opt);
      elAcctSelect.disabled = true;
      return false;
    }
    elAcctSelect.disabled = false;
    for (const acct of msAccounts) {
      const opt = document.createElement("option");
      opt.value = acct.id;
      opt.textContent = acct.email || acct.display_name;
      elAcctSelect.appendChild(opt);
    }
    if (!selectedAccountId || !msAccounts.some((a) => a.id === selectedAccountId)) {
      selectedAccountId = msAccounts[0].id;
    }
    elAcctSelect.value = selectedAccountId;
    return true;
  }

  async function loadCalendarsForAccount() {
    if (!selectedAccountId) {
      calendars = [];
      selectedCalendarId = null;
      renderCalendarsList();
      return;
    }
    try {
      calendars = (await OO.invoke("list_calendars", { accountId: selectedAccountId })) || [];
      const def = calendars.find((c) => c.is_default) || calendars[0] || null;
      if (!selectedCalendarId || !calendars.some((c) => c.calendar_id === selectedCalendarId)) {
        selectedCalendarId = def ? def.calendar_id : null;
        selectedCalendarColor = def ? GRAPH_CAL_COLORS[def.color] || "#0078d4" : "#0078d4";
      }
      renderCalendarsList();
    } catch (e) {
      OO.log(`Could not list calendars: ${e}`, "warn");
      calendars = [];
      renderCalendarsList();
    }
  }

  async function refreshEvents() {
    if (!selectedAccountId) {
      events = [];
      await renderAll();
      return;
    }
    if (isLoading) return;
    isLoading = true;
    OO.setStatus("Loading calendar events…");
    try {
      const view = lastView || (await renderAll());
      const startIso = view.fetch_start_iso;
      const endIso = view.fetch_end_iso;
      events =
        (await OO.invoke("fetch_calendar_events", {
          accountId: selectedAccountId,
          calendarId: selectedCalendarId,
          startIso,
          endIso,
        })) || [];
      await renderAll();
      OO.setStatus(`Calendar updated (${events.length} event${events.length === 1 ? "" : "s"} in range)`);
    } catch (e) {
      OO.log(`Calendar refresh failed: ${e}`, "err");
      try {
        events = (await OO.invoke("get_calendar_events")) || [];
        await renderAll();
      } catch (_) {}
    } finally {
      isLoading = false;
    }
  }

  // ==================== APPOINTMENT / MEETING MODAL ====================
  function syncAllDayInputs() {
    const allDay = elAllDay.checked;
    elStartTime.disabled = allDay;
    elEndTime.disabled = allDay;
  }

  function showEditorError(msg) {
    if (!msg) {
      elErr.classList.add("hidden");
      elErr.textContent = "";
    } else {
      elErr.classList.remove("hidden");
      elErr.textContent = msg;
    }
  }

  function openNewEditor({ dateKey = null, startTime = null, endTime = null, allDay = false, isMeeting = false, attendeeEmail = "" } = {}) {
    if (!selectedAccountId) {
      OO.log("Connect a Microsoft account in File → Account Information first.", "warn");
      return;
    }
    editingEvent = null;
    const now = new Date();
    const fallbackDate =
      dateKey ||
      anchorDateKey ||
      `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
    const nextHour = (now.getHours() + 1) % 24;
    const defStartTime = startTime || `${String(nextHour).padStart(2, "0")}:00`;
    const defEndTime = endTime || `${String((nextHour + 1) % 24).padStart(2, "0")}:00`;
    const defRem = OO.getAppSettings()?.options?.calendar_default_reminder_mins ?? 15;

    elModalTitle.textContent = isMeeting ? "New Meeting" : "New Appointment";
    elSubj.value = "";
    elAtt.value = attendeeEmail || "";
    elAttRow.classList.toggle("hidden", !isMeeting && !attendeeEmail);
    elLoc.value = "";
    elStartDate.value = fallbackDate;
    elStartTime.value = defStartTime;
    elEndDate.value = fallbackDate;
    elEndTime.value = defEndTime;
    elAllDay.checked = Boolean(allDay);
    elReminder.value = String(defRem);
    elShowAs.value = "busy";
    elNotes.value = "";
    btnDelete.classList.add("hidden");
    showEditorError("");
    syncAllDayInputs();

    OO.resetModalPosition(elModal);
    elModal.classList.remove("hidden");
    elSubj.focus();
  }

  async function openEditorForEvent(ev) {
    editingEvent = ev;
    const fields = await OO.invoke("format_calendar_event_for_editor", { event: ev });
    const hasAtts = Array.isArray(ev.attendees) && ev.attendees.length > 0;

    elModalTitle.textContent = hasAtts ? "Edit Meeting" : "Edit Appointment";
    elSubj.value = ev.subject || "";
    elAtt.value = (ev.attendees || []).map((a) => (typeof a === "string" ? a : a.address || "")).filter(Boolean).join("; ");
    elAttRow.classList.remove("hidden");
    elLoc.value = ev.location || "";
    elStartDate.value = fields.start_date;
    elStartTime.value = fields.start_time;
    elEndDate.value = fields.end_date;
    elEndTime.value = fields.end_time;
    elAllDay.checked = Boolean(ev.is_all_day);
    elReminder.value = ev.is_reminder_on === false ? "none" : String(ev.reminder_minutes_before_start ?? 15);
    elShowAs.value = ev.show_as || "busy";
    elNotes.value = ev.body_text || ev.body_preview || "";
    btnDelete.classList.remove("hidden");
    showEditorError("");
    syncAllDayInputs();

    OO.resetModalPosition(elModal);
    elModal.classList.remove("hidden");
    elSubj.focus();
  }

  function closeEditor() {
    elModal.classList.add("hidden");
    editingEvent = null;
  }

  async function saveEditor() {
    btnSave.disabled = true;
    showEditorError("");
    try {
      const saved = await OO.invoke("save_calendar_event_form", {
        accountId: selectedAccountId,
        calendarId: selectedCalendarId,
        eventId: editingEvent ? editingEvent.event_id : null,
        form: {
          subject: elSubj.value,
          start_date: elStartDate.value,
          start_time: elStartTime.value,
          end_date: elEndDate.value,
          end_time: elEndTime.value,
          is_all_day: elAllDay.checked,
          location: elLoc.value,
          body_text: elNotes.value,
          attendees_raw: elAtt.value,
          show_as: elShowAs.value || "busy",
          reminder_value: elReminder.value,
        },
      });
      OO.log(editingEvent ? `Updated "${saved.subject}".` : `Created "${saved.subject}".`, "ok");
      closeEditor();
      await refreshEvents();
      OO.invoke("poll_reminders_now", { openIfDue: false }).catch(() => {});
    } catch (e) {
      showEditorError(String(e));
    } finally {
      btnSave.disabled = false;
    }
  }

  async function deleteCurrentEvent() {
    if (!editingEvent) return;
    if (!window.confirm(`Delete "${editingEvent.subject || "(No title)"}" from your calendar?`)) {
      return;
    }
    btnDelete.disabled = true;
    try {
      await OO.invoke("delete_calendar_event", {
        accountId: selectedAccountId,
        eventId: editingEvent.event_id,
      });
      OO.log(`Deleted "${editingEvent.subject || "event"}".`, "warn");
      closeEditor();
      await refreshEvents();
    } catch (e) {
      showEditorError(String(e));
    } finally {
      btnDelete.disabled = false;
    }
  }

  // ==================== WIRING ====================
  elAcctSelect?.addEventListener("change", async () => {
    selectedAccountId = elAcctSelect.value || null;
    selectedCalendarId = null;
    await loadCalendarsForAccount();
    await refreshEvents();
  });

  document.getElementById("btn-cal-today")?.addEventListener("click", goToday);
  document.getElementById("btn-cal-prev")?.addEventListener("click", () => stepRange(-1));
  document.getElementById("btn-cal-next")?.addEventListener("click", () => stepRange(1));

  document.querySelectorAll(".cal-mode-rib, .cal-view-pill").forEach((btn) => {
    btn.addEventListener("click", () => setViewMode(btn.dataset.calMode));
  });

  document.getElementById("rib-cal-new-appt")?.addEventListener("click", () => openNewEditor({ isMeeting: false }));
  document.getElementById("rib-cal-new-meeting")?.addEventListener("click", () => openNewEditor({ isMeeting: true }));
  document.getElementById("rib-cal-today")?.addEventListener("click", goToday);
  document.getElementById("rib-cal-next7")?.addEventListener("click", () => {
    anchorDateKey = null;
    setViewMode("next7");
  });
  document.getElementById("rib-cal-refresh")?.addEventListener("click", async () => {
    await loadCalendarsForAccount();
    await refreshEvents();
    OO.invoke("poll_reminders_now", { openIfDue: false }).catch(() => {});
  });
  document.getElementById("rib-cal-reminders")?.addEventListener("click", () => {
    OO.openRemindersWindow().catch((e) => OO.log(`Reminders window error: ${e}`, "err"));
  });

  elAllDay?.addEventListener("change", syncAllDayInputs);
  btnSave?.addEventListener("click", saveEditor);
  btnDelete?.addEventListener("click", deleteCurrentEvent);
  document.getElementById("btn-cal-ed-cancel")?.addEventListener("click", closeEditor);
  document.getElementById("btn-cal-ed-x")?.addEventListener("click", closeEditor);
  elModal?.addEventListener("click", (e) => {
    if (e.target === elModal) closeEditor();
  });

  nowLineTimer = setInterval(updateNowLinePosition, 60_000);
  window.addEventListener("beforeunload", () => {
    if (nowLineTimer) clearInterval(nowLineTimer);
  });

  window.OOCalendar = {
    async onActivate() {
      try {
        const ui = await OO.invoke("get_ui_state");
        if (ui?.calendar_mode) viewMode = ui.calendar_mode;
      } catch (_) {}
      const hasAcct = populateAccountDropdown();
      await renderAll();
      if (hasAcct) {
        await loadCalendarsForAccount();
        await refreshEvents();
      }
    },
    refreshEvents,
    isEditorOpen: () => !elModal.classList.contains("hidden"),
    closeEditor,
    async jumpToIsoDate(iso) {
      const dk = await OO.invoke("iso_to_calendar_date_key", { iso }).catch(() => null);
      if (dk) {
        anchorDateKey = dk;
        miniBaseMonthKey = `${dk.slice(0, 7)}-01`;
        viewMode = "day";
      }
      const hasAcct = populateAccountDropdown();
      await renderAll();
      if (hasAcct) {
        await loadCalendarsForAccount();
        await refreshEvents();
      }
    },
    async openNewMeetingWith(email) {
      OO.switchMainView("calendar");
      const hasAcct = populateAccountDropdown();
      if (hasAcct && calendars.length === 0) {
        await loadCalendarsForAccount();
      }
      openNewEditor({ isMeeting: true, attendeeEmail: email || "" });
    },
  };
})();
