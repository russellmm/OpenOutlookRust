// Classic Microsoft Outlook Calendar workspace (Phase E)
(function initOutlookCalendar() {
  const OO = window.OO;
  if (!OO) return;

  const HOUR_HEIGHT = 48; // 48px per hour (24px per 30-min slot)
  const DAY_NAMES_FULL = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
  const DAY_NAMES_SHORT = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
  const DAY_LETTERS = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];
  const MONTH_NAMES = [
    "January", "February", "March", "April", "May", "June",
    "July", "August", "September", "October", "November", "December",
  ];
  const MONTH_SHORT = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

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

  // State
  let viewMode = localStorage.getItem("oo.cal.mode") || "month"; // "day" | "workweek" | "week" | "next7" | "month"
  let anchorDate = startOfDay(new Date());
  let miniBaseMonth = new Date(anchorDate.getFullYear(), anchorDate.getMonth(), 1);
  let selectedAccountId = null;
  let calendars = [];
  let selectedCalendarId = null;
  let selectedCalendarColor = "#0078d4";
  let events = [];
  let isLoading = false;
  let editingEvent = null; // null = creating new
  let nowLineTimer = null;

  function startOfDay(d) {
    return new Date(d.getFullYear(), d.getMonth(), d.getDate());
  }

  function addDays(d, n) {
    return new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);
  }

  function sameDay(a, b) {
    return (
      a.getFullYear() === b.getFullYear() &&
      a.getMonth() === b.getMonth() &&
      a.getDate() === b.getDate()
    );
  }

  function dateKey(d) {
    const y = d.getFullYear();
    const m = String(d.getMonth() + 1).padStart(2, "0");
    const day = String(d.getDate()).padStart(2, "0");
    return `${y}-${m}-${day}`;
  }

  function formatInputTime(d) {
    return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  }

  function formatShortTime(d) {
    const h = d.getHours();
    const m = d.getMinutes();
    const suffix = h >= 12 ? "PM" : "AM";
    const h12 = h % 12 || 12;
    return m === 0 ? `${h12} ${suffix}` : `${h12}:${String(m).padStart(2, "0")} ${suffix}`;
  }

  function parseEventDate(iso) {
    if (!iso) return null;
    // Normalize bare Graph timestamps to UTC if timezone offset is absent
    const trimmed = String(iso).trim();
    const hasTz = /(?:Z|[+-]\d{2}:?\d{2})$/i.test(trimmed);
    const d = new Date(hasTz ? trimmed : `${trimmed}Z`);
    return Number.isNaN(d.getTime()) ? null : d;
  }

  function escapeHtml(s) {
    return String(s || "")
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;");
  }

  function getWorkHours() {
    const opts = OO.getAppSettings()?.options;
    const parseHm = (str, fallbackMin) => {
      const m = /^(\d{1,2}):(\d{2})$/.exec(String(str || "").trim());
      if (!m) return fallbackMin;
      return Math.min(24 * 60, Math.max(0, Number(m[1]) * 60 + Number(m[2])));
    };
    const startMin = parseHm(opts?.calendar_work_start, 8 * 60);
    const endMin = parseHm(opts?.calendar_work_end, 17 * 60);
    return { startMin, endMin: endMin > startMin ? endMin : 17 * 60 };
  }

  function getVisibleDays() {
    if (viewMode === "day") {
      return [startOfDay(anchorDate)];
    }
    if (viewMode === "workweek") {
      const dow = anchorDate.getDay();
      const diffToMon = dow === 0 ? -6 : 1 - dow;
      const mon = addDays(anchorDate, diffToMon);
      return [0, 1, 2, 3, 4].map((i) => addDays(mon, i));
    }
    if (viewMode === "week") {
      const sun = addDays(anchorDate, -anchorDate.getDay());
      return [0, 1, 2, 3, 4, 5, 6].map((i) => addDays(sun, i));
    }
    if (viewMode === "next7") {
      const base = startOfDay(anchorDate);
      return [0, 1, 2, 3, 4, 5, 6].map((i) => addDays(base, i));
    }
    // Month grid: 5 or 6 weeks starting Sunday
    const first = new Date(anchorDate.getFullYear(), anchorDate.getMonth(), 1);
    const gridStart = addDays(first, -first.getDay());
    const last = new Date(anchorDate.getFullYear(), anchorDate.getMonth() + 1, 0);
    const totalDays = Math.ceil((first.getDay() + last.getDate()) / 7) * 7;
    const days = [];
    for (let i = 0; i < totalDays; i++) {
      days.push(addDays(gridStart, i));
    }
    return days;
  }

  function getFetchRange() {
    // Always fetch wide enough to cover both visible surface AND both mini-month calendars!
    const vis = getVisibleDays();
    const miniStart = new Date(miniBaseMonth.getFullYear(), miniBaseMonth.getMonth(), 1);
    const miniEnd = new Date(miniBaseMonth.getFullYear(), miniBaseMonth.getMonth() + 2, 0);
    const rangeStart = vis[0] < miniStart ? vis[0] : miniStart;
    const rangeEnd = vis[vis.length - 1] > miniEnd ? vis[vis.length - 1] : miniEnd;
    const start = addDays(rangeStart, -1);
    const end = addDays(rangeEnd, 2);
    return { startIso: start.toISOString(), endIso: end.toISOString() };
  }

  function syncModeButtons() {
    document.querySelectorAll(".cal-mode-rib, .cal-view-pill").forEach((b) => {
      b.classList.toggle("active", b.dataset.calMode === viewMode);
    });
  }

  function updateHeading() {
    const days = getVisibleDays();
    if (viewMode === "month") {
      elHeading.textContent = `${MONTH_NAMES[anchorDate.getMonth()]} ${anchorDate.getFullYear()}`;
    } else if (viewMode === "day") {
      elHeading.textContent = `${DAY_NAMES_FULL[anchorDate.getDay()]}, ${MONTH_NAMES[anchorDate.getMonth()]} ${anchorDate.getDate()}, ${anchorDate.getFullYear()}`;
    } else {
      const a = days[0];
      const b = days[days.length - 1];
      if (a.getMonth() === b.getMonth() && a.getFullYear() === b.getFullYear()) {
        elHeading.textContent = `${MONTH_NAMES[a.getMonth()]} ${a.getDate()} – ${b.getDate()}, ${a.getFullYear()}`;
      } else if (a.getFullYear() === b.getFullYear()) {
        elHeading.textContent = `${MONTH_SHORT[a.getMonth()]} ${a.getDate()} – ${MONTH_SHORT[b.getMonth()]} ${b.getDate()}, ${a.getFullYear()}`;
      } else {
        elHeading.textContent = `${MONTH_SHORT[a.getMonth()]} ${a.getDate()}, ${a.getFullYear()} – ${MONTH_SHORT[b.getMonth()]} ${b.getDate()}, ${b.getFullYear()}`;
      }
    }
  }

  function buildEventDaySet() {
    const set = new Set();
    for (const ev of events) {
      const s = parseEventDate(ev.start_iso);
      const e = parseEventDate(ev.end_iso) || s;
      if (!s) continue;
      let cur = startOfDay(s);
      const endLimit = startOfDay(ev.is_all_day ? addDays(e, -1) : e);
      const maxSpan = addDays(cur, 31);
      const stop = endLimit < cur ? cur : endLimit > maxSpan ? maxSpan : endLimit;
      while (cur <= stop) {
        set.add(dateKey(cur));
        cur = addDays(cur, 1);
      }
    }
    return set;
  }

  function renderMiniMonth(container, monthDate, showNav, eventDays, visibleKeySet) {
    const year = monthDate.getFullYear();
    const month = monthDate.getMonth();
    const today = startOfDay(new Date());
    const first = new Date(year, month, 1);
    const start = addDays(first, -first.getDay());

    container.innerHTML = "";

    const hdr = document.createElement("div");
    hdr.className = "cal-mini-hdr";
    if (showNav) {
      const prevBtn = document.createElement("button");
      prevBtn.className = "cal-mini-nav";
      prevBtn.textContent = "‹";
      prevBtn.title = "Previous month";
      prevBtn.addEventListener("click", () => {
        miniBaseMonth = new Date(miniBaseMonth.getFullYear(), miniBaseMonth.getMonth() - 1, 1);
        renderMiniCalendars();
        refreshEvents();
      });
      hdr.appendChild(prevBtn);
    }
    const title = document.createElement("div");
    title.className = "cal-mini-title";
    title.textContent = `${MONTH_NAMES[month]} ${year}`;
    hdr.appendChild(title);
    if (showNav) {
      const nextBtn = document.createElement("button");
      nextBtn.className = "cal-mini-nav";
      nextBtn.textContent = "›";
      nextBtn.title = "Next month";
      nextBtn.addEventListener("click", () => {
        miniBaseMonth = new Date(miniBaseMonth.getFullYear(), miniBaseMonth.getMonth() + 1, 1);
        renderMiniCalendars();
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

    for (let i = 0; i < 42; i++) {
      const d = addDays(start, i);
      const dk = dateKey(d);
      const cell = document.createElement("button");
      cell.type = "button";
      cell.className = "cal-mini-day";
      if (d.getMonth() !== month) cell.classList.add("other-month");
      if (sameDay(d, today)) cell.classList.add("is-today");
      if (sameDay(d, anchorDate)) cell.classList.add("is-selected");
      else if (viewMode !== "month" && visibleKeySet.has(dk)) cell.classList.add("in-range");
      if (eventDays.has(dk)) cell.classList.add("has-events");
      cell.textContent = String(d.getDate());
      cell.addEventListener("click", () => {
        anchorDate = startOfDay(d);
        renderAll();
        refreshEvents();
      });
      grid.appendChild(cell);
    }
    container.appendChild(grid);
  }

  function renderMiniCalendars() {
    const eventDays = buildEventDaySet();
    const visibleKeySet = new Set(getVisibleDays().map(dateKey));
    const nextMonth = new Date(miniBaseMonth.getFullYear(), miniBaseMonth.getMonth() + 1, 1);
    renderMiniMonth(elMini1, miniBaseMonth, true, eventDays, visibleKeySet);
    renderMiniMonth(elMini2, nextMonth, false, eventDays, visibleKeySet);
  }

  function eventOccursOnDay(ev, dayDate) {
    const s = parseEventDate(ev.start_iso);
    const e = parseEventDate(ev.end_iso) || s;
    if (!s) return false;
    const dayStart = startOfDay(dayDate);
    const dayEnd = addDays(dayStart, 1);
    if (ev.is_all_day) {
      const sDay = startOfDay(s);
      const eDay = startOfDay(e);
      const effectiveEnd = eDay > sDay ? eDay : addDays(sDay, 1);
      return dayStart >= sDay && dayStart < effectiveEnd;
    }
    return s < dayEnd && e > dayStart;
  }

  function showAsClass(showAs) {
    const s = String(showAs || "busy").toLowerCase();
    if (s === "free") return "ev-free";
    if (s === "tentative") return "ev-tentative";
    if (s === "oof") return "ev-oof";
    if (s === "workingelsewhere") return "ev-elsewhere";
    return "ev-busy";
  }

  function renderMonthGrid() {
    const days = getVisibleDays();
    const weeks = days.length / 7;
    const today = startOfDay(new Date());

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
    grid.style.gridTemplateRows = `repeat(${weeks}, minmax(0, 1fr))`;

    for (const d of days) {
      const cell = document.createElement("div");
      cell.className = "cal-month-cell";
      if (d.getMonth() !== anchorDate.getMonth()) cell.classList.add("other-month");
      if (sameDay(d, today)) cell.classList.add("is-today");
      if (sameDay(d, anchorDate)) cell.classList.add("is-selected");
      if (d.getDay() === 0 || d.getDay() === 6) cell.classList.add("is-weekend");

      const numRow = document.createElement("div");
      numRow.className = "cal-month-day-row";
      const badge = document.createElement("span");
      badge.className = "cal-month-day-num";
      badge.textContent =
        d.getDate() === 1 ? `${MONTH_SHORT[d.getMonth()]} 1` : String(d.getDate());
      numRow.appendChild(badge);
      cell.appendChild(numRow);

      const dayEvs = events
        .filter((ev) => eventOccursOnDay(ev, d))
        .sort((a, b) => {
          if (a.is_all_day !== b.is_all_day) return a.is_all_day ? -1 : 1;
          return (a.start_iso || "").localeCompare(b.start_iso || "");
        });

      const list = document.createElement("div");
      list.className = "cal-month-events";
      const maxVisible = weeks >= 6 ? 3 : 4;
      for (const ev of dayEvs.slice(0, maxVisible)) {
        const pill = document.createElement("button");
        pill.type = "button";
        pill.className = `cal-month-pill ${showAsClass(ev.show_as)}${ev.is_all_day ? " all-day" : ""}`;
        pill.style.setProperty("--cal-accent", selectedCalendarColor);
        const s = parseEventDate(ev.start_iso);
        const timeStr = ev.is_all_day || !s ? "" : `<span class="cal-pill-time">${escapeHtml(formatShortTime(s))}</span> `;
        pill.innerHTML = `${timeStr}<span class="cal-pill-subj">${escapeHtml(ev.subject || "(No title)")}</span>`;
        pill.title = `${ev.subject || "(No title)"}${ev.location ? `\nLocation: ${ev.location}` : ""}`;
        pill.addEventListener("click", (e) => {
          e.stopPropagation();
          openEditorForEvent(ev);
        });
        list.appendChild(pill);
      }
      if (dayEvs.length > maxVisible) {
        const more = document.createElement("button");
        more.type = "button";
        more.className = "cal-month-more";
        more.textContent = `+${dayEvs.length - maxVisible} more`;
        more.addEventListener("click", (e) => {
          e.stopPropagation();
          anchorDate = startOfDay(d);
          setViewMode("day");
        });
        list.appendChild(more);
      }
      cell.appendChild(list);

      cell.addEventListener("click", () => {
        anchorDate = startOfDay(d);
        renderAll();
      });
      cell.addEventListener("dblclick", () => {
        const st = new Date(d.getFullYear(), d.getMonth(), d.getDate(), 9, 0);
        const en = new Date(d.getFullYear(), d.getMonth(), d.getDate(), 10, 0);
        openNewEditor({ start: st, end: en, isMeeting: false });
      });

      grid.appendChild(cell);
    }

    wrap.appendChild(grid);
    elSurface.innerHTML = "";
    elSurface.appendChild(wrap);
  }

  function layoutDayEvents(dayEvs, dayDate) {
    const dayStart = startOfDay(dayDate).getTime();
    const dayEnd = addDays(dayDate, 1).getTime();
    const items = dayEvs
      .map((ev) => {
        const s = parseEventDate(ev.start_iso);
        const e = parseEventDate(ev.end_iso) || (s ? new Date(s.getTime() + 30 * 60000) : null);
        if (!s || !e) return null;
        const clampedStart = Math.max(s.getTime(), dayStart);
        const clampedEnd = Math.min(Math.max(e.getTime(), clampedStart + 15 * 60000), dayEnd);
        const startMin = (clampedStart - dayStart) / 60000;
        const endMin = Math.max(startMin + 20, (clampedEnd - dayStart) / 60000);
        return { ev, startMin, endMin, col: 0, totalCols: 1 };
      })
      .filter(Boolean)
      .sort((a, b) => a.startMin - b.startMin || b.endMin - a.endMin);

    // Greedy overlap clusters
    let cluster = [];
    let clusterEnd = -1;
    const flushCluster = () => {
      if (cluster.length === 0) return;
      const cols = [];
      for (const item of cluster) {
        let placed = -1;
        for (let c = 0; c < cols.length; c++) {
          if (cols[c] <= item.startMin) {
            placed = c;
            cols[c] = item.endMin;
            break;
          }
        }
        if (placed === -1) {
          placed = cols.length;
          cols.push(item.endMin);
        }
        item.col = placed;
      }
      for (const item of cluster) {
        item.totalCols = cols.length;
      }
      cluster = [];
      clusterEnd = -1;
    };

    for (const item of items) {
      if (cluster.length > 0 && item.startMin >= clusterEnd) {
        flushCluster();
      }
      cluster.push(item);
      if (item.endMin > clusterEnd) clusterEnd = item.endMin;
    }
    flushCluster();
    return items;
  }

  function renderTimedGrid() {
    const days = getVisibleDays();
    const today = startOfDay(new Date());
    const { startMin: workStart, endMin: workEnd } = getWorkHours();

    const wrap = document.createElement("div");
    wrap.className = "cal-timed-wrap";

    // Sticky day column headers
    const hdr = document.createElement("div");
    hdr.className = "cal-timed-header";
    hdr.style.gridTemplateColumns = `58px repeat(${days.length}, minmax(0, 1fr))`;

    const gutterHdr = document.createElement("div");
    gutterHdr.className = "cal-time-gutter-hdr";
    hdr.appendChild(gutterHdr);

    for (const d of days) {
      const col = document.createElement("div");
      col.className = `cal-day-hdr${sameDay(d, today) ? " is-today" : ""}`;
      col.innerHTML = `<span class="cal-day-hdr-dow">${DAY_NAMES_SHORT[d.getDay()]}</span><span class="cal-day-hdr-num">${d.getDate()}</span>`;
      col.addEventListener("click", () => {
        anchorDate = startOfDay(d);
        if (viewMode !== "day") setViewMode("day");
      });
      hdr.appendChild(col);
    }
    wrap.appendChild(hdr);

    // All-day strip
    const allDayRow = document.createElement("div");
    allDayRow.className = "cal-allday-row";
    allDayRow.style.gridTemplateColumns = `58px repeat(${days.length}, minmax(0, 1fr))`;

    const adLabel = document.createElement("div");
    adLabel.className = "cal-allday-gutter";
    adLabel.textContent = "All day";
    allDayRow.appendChild(adLabel);

    for (const d of days) {
      const adCell = document.createElement("div");
      adCell.className = "cal-allday-cell";
      const adEvents = events.filter((ev) => ev.is_all_day && eventOccursOnDay(ev, d));
      for (const ev of adEvents) {
        const pill = document.createElement("button");
        pill.type = "button";
        pill.className = `cal-month-pill all-day ${showAsClass(ev.show_as)}`;
        pill.style.setProperty("--cal-accent", selectedCalendarColor);
        pill.textContent = ev.subject || "(No title)";
        pill.addEventListener("click", (e) => {
          e.stopPropagation();
          openEditorForEvent(ev);
        });
        adCell.appendChild(pill);
      }
      adCell.addEventListener("dblclick", () => {
        openNewEditor({ start: startOfDay(d), end: addDays(d, 1), allDay: true, isMeeting: false });
      });
      allDayRow.appendChild(adCell);
    }
    wrap.appendChild(allDayRow);

    // Scrollable 24-hour body
    const scroller = document.createElement("div");
    scroller.className = "cal-timed-scroll";

    const bodyGrid = document.createElement("div");
    bodyGrid.className = "cal-timed-body";
    bodyGrid.style.gridTemplateColumns = `58px repeat(${days.length}, minmax(0, 1fr))`;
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
    for (const d of days) {
      const col = document.createElement("div");
      col.className = `cal-day-col${sameDay(d, today) ? " is-today" : ""}`;
      const isWeekend = d.getDay() === 0 || d.getDay() === 6;

      // 48 half-hour slots with Classic Outlook work-hours shading
      for (let slot = 0; slot < 48; slot++) {
        const slotMin = slot * 30;
        const isWork = !isWeekend && slotMin >= workStart && slotMin < workEnd;
        const slotEl = document.createElement("div");
        slotEl.className = `cal-half-slot${slot % 2 === 0 ? " hour-start" : " half-start"}${isWork ? " work-hour" : " off-hour"}`;
        slotEl.style.height = `${HOUR_HEIGHT / 2}px`;
        slotEl.addEventListener("dblclick", () => {
          const st = new Date(d.getFullYear(), d.getMonth(), d.getDate(), Math.floor(slotMin / 60), slotMin % 60);
          const en = new Date(st.getTime() + 30 * 60000);
          openNewEditor({ start: st, end: en, isMeeting: false });
        });
        col.appendChild(slotEl);
      }

      // Positioned timed events
      const timedEvs = events.filter((ev) => !ev.is_all_day && eventOccursOnDay(ev, d));
      const laidOut = layoutDayEvents(timedEvs, d);
      for (const item of laidOut) {
        const block = document.createElement("button");
        block.type = "button";
        block.className = `cal-timed-event ${showAsClass(item.ev.show_as)}`;
        block.style.setProperty("--cal-accent", selectedCalendarColor);
        const topPx = (item.startMin / 60) * HOUR_HEIGHT;
        const heightPx = Math.max(20, ((item.endMin - item.startMin) / 60) * HOUR_HEIGHT - 2);
        const widthPct = 100 / item.totalCols;
        const leftPct = item.col * widthPct;
        block.style.top = `${topPx}px`;
        block.style.height = `${heightPx}px`;
        block.style.left = `calc(${leftPct}% + 2px)`;
        block.style.width = `calc(${widthPct}% - 5px)`;

        const s = parseEventDate(item.ev.start_iso);
        const e = parseEventDate(item.ev.end_iso);
        const timeText = s && e ? `${formatShortTime(s)} – ${formatShortTime(e)}` : "";
        block.innerHTML = `
          <div class="cal-ev-title">${escapeHtml(item.ev.subject || "(No title)")}</div>
          ${heightPx >= 34 && timeText ? `<div class="cal-ev-meta">${escapeHtml(timeText)}</div>` : ""}
          ${heightPx >= 50 && item.ev.location ? `<div class="cal-ev-meta">${escapeHtml(item.ev.location)}</div>` : ""}
        `;
        block.title = `${item.ev.subject || "(No title)"}\n${timeText}${item.ev.location ? `\nLocation: ${item.ev.location}` : ""}`;
        block.addEventListener("click", (evClick) => {
          evClick.stopPropagation();
          openEditorForEvent(item.ev);
        });
        col.appendChild(block);
      }

      // Live current-time red indicator bar on Today
      if (sameDay(d, today)) {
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

    // Auto-scroll to 30 min before work hours start (e.g. 7:30 AM)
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

  function renderAll() {
    syncModeButtons();
    updateHeading();
    renderMiniCalendars();
    if (!selectedAccountId) {
      elSurface.innerHTML =
        '<div class="empty-state">Sign in to a Microsoft 365 / Outlook.com account in <strong>File → Account Information</strong> to view and manage your Calendar.</div>';
      return;
    }
    if (viewMode === "month") {
      renderMonthGrid();
    } else {
      renderTimedGrid();
    }
    OO.setItemsStatus(`Events: ${events.length}`);
  }

  function setViewMode(mode) {
    viewMode = mode;
    if (mode !== "next7") {
      localStorage.setItem("oo.cal.mode", mode);
    }
    renderAll();
    refreshEvents();
  }

  function stepRange(dir) {
    if (viewMode === "month") {
      anchorDate = new Date(anchorDate.getFullYear(), anchorDate.getMonth() + dir, 1);
      miniBaseMonth = new Date(anchorDate.getFullYear(), anchorDate.getMonth(), 1);
    } else if (viewMode === "day") {
      anchorDate = addDays(anchorDate, dir);
    } else {
      anchorDate = addDays(anchorDate, dir * 7);
    }
    if (
      anchorDate.getFullYear() !== miniBaseMonth.getFullYear() ||
      anchorDate.getMonth() < miniBaseMonth.getMonth() ||
      anchorDate.getMonth() > miniBaseMonth.getMonth() + 1
    ) {
      miniBaseMonth = new Date(anchorDate.getFullYear(), anchorDate.getMonth(), 1);
    }
    renderAll();
    refreshEvents();
  }

  function goToday() {
    anchorDate = startOfDay(new Date());
    miniBaseMonth = new Date(anchorDate.getFullYear(), anchorDate.getMonth(), 1);
    renderAll();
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
      renderAll();
      return;
    }
    if (isLoading) return;
    isLoading = true;
    OO.setStatus("Loading calendar events…");
    try {
      const { startIso, endIso } = getFetchRange();
      events =
        (await OO.invoke("fetch_calendar_events", {
          accountId: selectedAccountId,
          calendarId: selectedCalendarId,
          startIso,
          endIso,
        })) || [];
      renderAll();
      OO.setStatus(`Calendar updated (${events.length} event${events.length === 1 ? "" : "s"} in range)`);
    } catch (e) {
      OO.log(`Calendar refresh failed: ${e}`, "err");
      // Fallback to cached events if offline
      try {
        events = (await OO.invoke("get_calendar_events")) || [];
        renderAll();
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

  function openNewEditor({ start, end, allDay = false, isMeeting = false, attendeeEmail = "" } = {}) {
    if (!selectedAccountId) {
      OO.log("Connect a Microsoft account in File → Account Information first.", "warn");
      return;
    }
    editingEvent = null;
    const now = new Date();
    const defStart = start || new Date(now.getFullYear(), now.getMonth(), now.getDate(), now.getHours() + 1, 0);
    const defEnd = end || new Date(defStart.getTime() + 60 * 60000);
    const defRem = OO.getAppSettings()?.options?.calendar_default_reminder_mins ?? 15;

    elModalTitle.textContent = isMeeting ? "New Meeting" : "New Appointment";
    elSubj.value = "";
    elAtt.value = attendeeEmail || "";
    elAttRow.classList.toggle("hidden", !isMeeting && !attendeeEmail);
    elLoc.value = "";
    elStartDate.value = dateKey(defStart);
    elStartTime.value = formatInputTime(defStart);
    elEndDate.value = dateKey(defEnd);
    elEndTime.value = formatInputTime(defEnd);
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

  function openEditorForEvent(ev) {
    editingEvent = ev;
    const s = parseEventDate(ev.start_iso) || new Date();
    const e = parseEventDate(ev.end_iso) || new Date(s.getTime() + 30 * 60000);
    const hasAtts = Array.isArray(ev.attendees) && ev.attendees.length > 0;

    elModalTitle.textContent = hasAtts ? "Edit Meeting" : "Edit Appointment";
    elSubj.value = ev.subject || "";
    elAtt.value = (ev.attendees || []).join("; ");
    elAttRow.classList.remove("hidden");
    elLoc.value = ev.location || "";
    elStartDate.value = dateKey(s);
    elStartTime.value = formatInputTime(s);
    const displayEnd = ev.is_all_day && e > s ? addDays(e, -1) : e;
    elEndDate.value = dateKey(displayEnd);
    elEndTime.value = formatInputTime(e);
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
    const subject = elSubj.value.trim();
    if (!subject) {
      showEditorError("Please enter a title for the appointment.");
      elSubj.focus();
      return;
    }
    const allDay = elAllDay.checked;
    let startIso = "";
    let endIso = "";
    if (allDay) {
      const sd = elStartDate.value;
      const ed = elEndDate.value || sd;
      if (!sd) {
        showEditorError("Please select a start date.");
        return;
      }
      // Graph requires all-day start/end at 00:00:00Z with end = day after inclusive end date
      const [sy, sm, sday] = sd.split("-").map(Number);
      const [ey, em, eday] = ed.split("-").map(Number);
      const sUtc = new Date(Date.UTC(sy, sm - 1, sday, 0, 0, 0));
      let eUtc = new Date(Date.UTC(ey, em - 1, eday + 1, 0, 0, 0));
      if (eUtc <= sUtc) {
        eUtc = new Date(Date.UTC(sy, sm - 1, sday + 1, 0, 0, 0));
      }
      startIso = sUtc.toISOString();
      endIso = eUtc.toISOString();
    } else {
      const sDate = new Date(`${elStartDate.value}T${elStartTime.value || "09:00"}`);
      const eDate = new Date(`${elEndDate.value || elStartDate.value}T${elEndTime.value || "10:00"}`);
      if (Number.isNaN(sDate.getTime()) || Number.isNaN(eDate.getTime())) {
        showEditorError("Please enter valid start and end dates and times.");
        return;
      }
      if (eDate <= sDate) {
        showEditorError("End time must be after start time.");
        return;
      }
      startIso = sDate.toISOString();
      endIso = eDate.toISOString();
    }

    const attendees = elAtt.value
      .split(/[;,]/)
      .map((s) => s.trim())
      .filter((s) => s.includes("@"));
    const remVal = elReminder.value;
    const isReminderOn = remVal !== "none";
    const reminderMins = isReminderOn ? Number(remVal) || 0 : 0;

    btnSave.disabled = true;
    showEditorError("");
    try {
      await OO.invoke("save_calendar_event", {
        accountId: selectedAccountId,
        calendarId: selectedCalendarId,
        eventId: editingEvent ? editingEvent.event_id : null,
        input: {
          subject,
          start_iso: startIso,
          end_iso: endIso,
          is_all_day: allDay,
          location: elLoc.value.trim(),
          body_text: elNotes.value,
          attendees,
          show_as: elShowAs.value || "busy",
          is_reminder_on: isReminderOn,
          reminder_minutes_before_start: reminderMins,
        },
      });
      OO.log(editingEvent ? `Updated "${subject}".` : `Created "${subject}".`, "ok");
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
    anchorDate = startOfDay(new Date());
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

  // Keep current-time red line fresh every minute
  nowLineTimer = setInterval(updateNowLinePosition, 60_000);
  window.addEventListener("beforeunload", () => {
    if (nowLineTimer) clearInterval(nowLineTimer);
  });

  window.OOCalendar = {
    async onActivate() {
      const hasAcct = populateAccountDropdown();
      renderAll();
      if (hasAcct) {
        await loadCalendarsForAccount();
        await refreshEvents();
      }
    },
    refreshEvents,
    isEditorOpen: () => !elModal.classList.contains("hidden"),
    closeEditor,
    async jumpToIsoDate(iso) {
      const d = parseEventDate(iso);
      if (d) {
        anchorDate = startOfDay(d);
        miniBaseMonth = new Date(d.getFullYear(), d.getMonth(), 1);
        viewMode = "day";
      }
      const hasAcct = populateAccountDropdown();
      renderAll();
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
