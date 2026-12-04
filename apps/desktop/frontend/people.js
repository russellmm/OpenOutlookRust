// Classic Microsoft Outlook People (Contacts) workspace (Phase E)
(function initOutlookPeople() {
  const OO = window.OO;
  if (!OO) return;

  const AVATAR_PALETTE = [
    "#0078d4", "#107c10", "#8764b8", "#c239b3", "#ca5010",
    "#038387", "#498205", "#986f0b", "#d13438", "#005a9e",
  ];
  const ALPHA_ITEMS = ["123", ..."abcdefghijklmnopqrstuvwxyz".split("")];

  // DOM refs
  const elWorkspace = document.getElementById("view-people");
  const elAcctSelect = document.getElementById("ppl-account-select");
  const elFoldersList = document.getElementById("ppl-folders-list");
  const elAlphaBar = document.getElementById("ppl-alpha-bar");
  const elSearch = document.getElementById("ppl-search");
  const elCountBadge = document.getElementById("ppl-count-badge");
  const elListBody = document.getElementById("ppl-list-body");
  const elDetailPane = document.getElementById("ppl-detail-pane");
  const elDetailBody = document.getElementById("ppl-detail-body");

  // Modal refs
  const elModal = document.getElementById("contact-editor-modal");
  const elModalTitle = document.getElementById("ppl-ed-title");
  const elGiven = document.getElementById("ppl-ed-given");
  const elSurname = document.getElementById("ppl-ed-surname");
  const elDisplay = document.getElementById("ppl-ed-display");
  const elCompany = document.getElementById("ppl-ed-company");
  const elJobTitle = document.getElementById("ppl-ed-title-inp");
  const elEmail1 = document.getElementById("ppl-ed-email1");
  const elEmail2 = document.getElementById("ppl-ed-email2");
  const elMobile = document.getElementById("ppl-ed-mobile");
  const elBusiness = document.getElementById("ppl-ed-business");
  const elHome = document.getElementById("ppl-ed-home");
  const elNotes = document.getElementById("ppl-ed-notes");
  const elErr = document.getElementById("ppl-ed-error");
  const btnDelete = document.getElementById("btn-ppl-ed-delete");
  const btnSave = document.getElementById("btn-ppl-ed-save");

  // State
  let viewMode = localStorage.getItem("oo.ppl.mode") || "people"; // "people" | "list"
  let selectedAccountId = null;
  let folders = [];
  let selectedFolderId = "default";
  let contacts = [];
  let selectedContactId = null;
  let sortCol = "name"; // "name" | "company" | "title" | "email" | "phone"
  let sortDir = "asc";
  let editingContact = null;
  let displayManuallyEdited = false;
  let isLoading = false;

  // Photo cache: `${accountId}|${contactId}` -> dataUrl | null
  const photoCache = new Map();
  const photoInFlight = new Set();

  function escapeHtml(s) {
    return String(s || "")
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;");
  }

  function hashColor(text) {
    let h = 0;
    const s = String(text || "?");
    for (let i = 0; i < s.length; i++) {
      h = (h * 31 + s.charCodeAt(i)) >>> 0;
    }
    return AVATAR_PALETTE[h % AVATAR_PALETTE.length];
  }

  function initialsFor(name) {
    const clean = String(name || "").trim();
    if (!clean) return "?";
    const parts = clean.split(/\s+/).filter(Boolean);
    if (parts.length >= 2) {
      return (parts[0][0] + parts[parts.length - 1][0]).toUpperCase();
    }
    return clean.slice(0, 2).toUpperCase();
  }

  function primaryEmail(c) {
    return (Array.isArray(c.emails) && c.emails[0]) || "";
  }

  function primaryPhone(c) {
    return (
      c.mobile_phone ||
      (Array.isArray(c.business_phones) && c.business_phones[0]) ||
      (Array.isArray(c.home_phones) && c.home_phones[0]) ||
      (Array.isArray(c.phones) && c.phones[0]) ||
      ""
    );
  }

  function photoKey(c) {
    return `${c.account_id || selectedAccountId || ""}|${c.contact_id}`;
  }

  function avatarMarkup(c, sizeClass) {
    const key = photoKey(c);
    const cached = photoCache.get(key);
    const color = hashColor(c.display_name || primaryEmail(c));
    const init = escapeHtml(initialsFor(c.display_name || primaryEmail(c)));
    if (cached) {
      return `<div class="ppl-avatar ${sizeClass}" data-photo-key="${escapeHtml(key)}" style="background:${color};"><img src="${cached}" alt=""></div>`;
    }
    return `<div class="ppl-avatar ${sizeClass}" data-photo-key="${escapeHtml(key)}" style="background:${color};">${init}</div>`;
  }

  async function queuePhotoLoads(list) {
    const pending = list.filter((c) => {
      if (!c.contact_id || !selectedAccountId) return false;
      const k = photoKey(c);
      return !photoCache.has(k) && !photoInFlight.has(k);
    });
    if (pending.length === 0) return;

    const batch = pending.slice(0, 40);
    let idx = 0;
    const worker = async () => {
      while (idx < batch.length) {
        const c = batch[idx++];
        const k = photoKey(c);
        if (photoCache.has(k) || photoInFlight.has(k)) continue;
        photoInFlight.add(k);
        try {
          const dataUrl = await OO.invoke("get_contact_photo", {
            accountId: c.account_id || selectedAccountId,
            contactId: c.contact_id,
          });
          photoCache.set(k, dataUrl || null);
          if (dataUrl) {
            document.querySelectorAll(`[data-photo-key="${CSS.escape(k)}"]`).forEach((el) => {
              el.innerHTML = `<img src="${dataUrl}" alt="">`;
            });
          }
        } catch (_) {
          photoCache.set(k, null);
        } finally {
          photoInFlight.delete(k);
        }
      }
    };
    await Promise.all([worker(), worker(), worker(), worker()]);
  }

  function getFilteredAndSorted() {
    const needle = (elSearch?.value || "").trim().toLowerCase();
    let list = contacts;
    if (needle) {
      list = contacts.filter((c) => {
        const hay = [
          c.display_name,
          c.given_name,
          c.surname,
          c.company,
          c.job_title,
          ...(c.emails || []),
          c.mobile_phone,
          ...(c.business_phones || []),
          ...(c.home_phones || []),
          ...(c.phones || []),
        ]
          .filter(Boolean)
          .join(" ")
          .toLowerCase();
        return hay.includes(needle);
      });
    }
    const mult = sortDir === "desc" ? -1 : 1;
    const keyOf = (c) => {
      if (sortCol === "company") return (c.company || "").toLowerCase();
      if (sortCol === "title") return (c.job_title || "").toLowerCase();
      if (sortCol === "email") return primaryEmail(c).toLowerCase();
      if (sortCol === "phone") return primaryPhone(c).toLowerCase();
      return (c.display_name || primaryEmail(c) || "").toLowerCase();
    };
    return [...list].sort((a, b) => keyOf(a).localeCompare(keyOf(b)) * mult);
  }

  function getSelectedContact() {
    return contacts.find((c) => c.contact_id === selectedContactId) || null;
  }

  function updateRibbonState() {
    document.querySelectorAll(".ppl-mode-rib").forEach((b) => {
      b.classList.toggle("active", b.dataset.pplMode === viewMode);
    });
    elWorkspace.classList.toggle("is-list-mode", viewMode === "list");
    elDetailPane.classList.toggle("hidden", viewMode === "list");

    const sel = getSelectedContact();
    const hasEmail = Boolean(sel && primaryEmail(sel));
    const bEmail = document.getElementById("rib-ppl-email");
    const bMeeting = document.getElementById("rib-ppl-meeting");
    const bEdit = document.getElementById("rib-ppl-edit");
    const bDel = document.getElementById("rib-ppl-delete");
    if (bEmail) bEmail.disabled = !hasEmail;
    if (bMeeting) bMeeting.disabled = !hasEmail;
    if (bEdit) bEdit.disabled = !sel;
    if (bDel) bDel.disabled = !sel;
  }

  function renderAlphaBar() {
    if (!elAlphaBar || elAlphaBar.childElementCount > 0) return;
    for (const ch of ALPHA_ITEMS) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "ppl-alpha-btn";
      btn.textContent = ch;
      btn.title = ch === "123" ? "Jump to symbols/numbers" : `Jump to "${ch.toUpperCase()}"`;
      btn.addEventListener("click", () => jumpToLetter(ch));
      elAlphaBar.appendChild(btn);
    }
  }

  function jumpToLetter(ch) {
    const rows = getFilteredAndSorted();
    if (rows.length === 0) return;
    let found = null;
    if (ch === "123") {
      found = rows.find((c) => !/^[a-z]/i.test((c.display_name || primaryEmail(c) || "").trim()));
    } else {
      const upper = ch.toUpperCase();
      found = rows.find((c) => (c.display_name || primaryEmail(c) || "").trim().toUpperCase().startsWith(upper));
      if (!found) {
        found = rows.find((c) => (c.display_name || primaryEmail(c) || "").trim().toUpperCase() >= upper);
      }
    }
    if (!found) return;
    selectedContactId = found.contact_id;
    renderAll();
    const rowEl = elListBody.querySelector(`[data-contact-id="${CSS.escape(found.contact_id)}"]`);
    rowEl?.scrollIntoView({ block: "nearest" });
  }

  function renderFolders() {
    elFoldersList.innerHTML = "";
    if (!selectedAccountId) {
      elFoldersList.innerHTML = '<div class="cal-sidebar-empty">No Microsoft account connected.</div>';
      return;
    }
    const list = folders.length > 0 ? folders : [{ folder_id: "default", name: "Contacts", is_default: true }];
    for (const f of list) {
      const btn = document.createElement("button");
      btn.type = "button";
      const active = f.folder_id === selectedFolderId;
      btn.className = `ppl-folder-item${active ? " active" : ""}`;
      btn.innerHTML = `
        <svg class="ic ic-sm" viewBox="0 0 24 24"><path d="M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/></svg>
        <span class="ppl-folder-name">${escapeHtml(f.name)}</span>
      `;
      btn.addEventListener("click", () => {
        selectedFolderId = f.folder_id;
        renderFolders();
        refreshContacts();
      });
      elFoldersList.appendChild(btn);
    }
  }

  function renderDetailCard() {
    const c = getSelectedContact();
    if (!c) {
      elDetailBody.innerHTML = `
        <div class="ppl-detail-empty">
          <svg class="ic" style="width:44px;height:44px;opacity:0.3;" viewBox="0 0 24 24"><path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/></svg>
          <div>Select a contact to view details</div>
        </div>`;
      return;
    }

    const email = primaryEmail(c);
    const subtitle = [c.job_title, c.company].filter(Boolean).join(" · ");
    const emails = (c.emails || []).filter(Boolean);
    const bizPhones = (c.business_phones || []).filter(Boolean);
    const homePhones = (c.home_phones || []).filter(Boolean);
    const fallbackPhones =
      !c.mobile_phone && bizPhones.length === 0 && homePhones.length === 0
        ? (c.phones || []).filter(Boolean)
        : [];

    const rowsHtml = [];
    if (emails.length > 0) {
      const links = emails
        .map(
          (em) =>
            `<button type="button" class="ppl-email-link" data-email="${escapeHtml(em)}" title="Send email to ${escapeHtml(em)}">${escapeHtml(em)}</button>`
        )
        .join("");
      rowsHtml.push(`<div class="ppl-kv-row"><div class="ppl-kv-label">Email</div><div class="ppl-kv-val ppl-kv-stack">${links}</div></div>`);
    }
    if (c.mobile_phone) {
      rowsHtml.push(`<div class="ppl-kv-row"><div class="ppl-kv-label">Mobile</div><div class="ppl-kv-val">${escapeHtml(c.mobile_phone)}</div></div>`);
    }
    if (bizPhones.length > 0) {
      rowsHtml.push(`<div class="ppl-kv-row"><div class="ppl-kv-label">Work</div><div class="ppl-kv-val">${bizPhones.map(escapeHtml).join("<br>")}</div></div>`);
    }
    if (homePhones.length > 0) {
      rowsHtml.push(`<div class="ppl-kv-row"><div class="ppl-kv-label">Home</div><div class="ppl-kv-val">${homePhones.map(escapeHtml).join("<br>")}</div></div>`);
    }
    if (fallbackPhones.length > 0) {
      rowsHtml.push(`<div class="ppl-kv-row"><div class="ppl-kv-label">Phone</div><div class="ppl-kv-val">${fallbackPhones.map(escapeHtml).join("<br>")}</div></div>`);
    }
    if (c.company) {
      rowsHtml.push(`<div class="ppl-kv-row"><div class="ppl-kv-label">Company</div><div class="ppl-kv-val">${escapeHtml(c.company)}</div></div>`);
    }
    if (c.job_title) {
      rowsHtml.push(`<div class="ppl-kv-row"><div class="ppl-kv-label">Job title</div><div class="ppl-kv-val">${escapeHtml(c.job_title)}</div></div>`);
    }

    elDetailBody.innerHTML = `
      <div class="ppl-card-hero">
        ${avatarMarkup(c, "ppl-avatar-lg")}
        <div class="ppl-hero-info">
          <h2 class="ppl-hero-name">${escapeHtml(c.display_name || email || "(Unnamed)")}</h2>
          ${subtitle ? `<div class="ppl-hero-sub">${escapeHtml(subtitle)}</div>` : ""}
          <div class="ppl-hero-actions">
            <button type="button" id="ppl-act-email" class="btn btn-primary btn-small"${email ? "" : " disabled"}>✉ Send Email</button>
            <button type="button" id="ppl-act-meeting" class="btn btn-small"${email ? "" : " disabled"}>📅 Meeting</button>
            <button type="button" id="ppl-act-edit" class="btn btn-small">✎ Edit</button>
            <button type="button" id="ppl-act-delete" class="btn btn-small btn-danger">Delete</button>
          </div>
        </div>
      </div>

      <div class="ppl-card-section">
        <div class="ppl-card-section-title">Contact</div>
        ${rowsHtml.length > 0 ? rowsHtml.join("") : '<div class="muted" style="font-size:12.5px;">No contact details recorded.</div>'}
      </div>

      ${
        c.notes && c.notes.trim()
          ? `<div class="ppl-card-section">
              <div class="ppl-card-section-title">Notes</div>
              <div class="ppl-notes-text">${escapeHtml(c.notes)}</div>
            </div>`
          : ""
      }
    `;

    elDetailBody.querySelectorAll(".ppl-email-link").forEach((btn) => {
      btn.addEventListener("click", () => OO.openComposeTo(btn.dataset.email, selectedAccountId));
    });
    document.getElementById("ppl-act-email")?.addEventListener("click", () => {
      if (email) OO.openComposeTo(email, selectedAccountId);
    });
    document.getElementById("ppl-act-meeting")?.addEventListener("click", () => {
      if (email) window.OOCalendar?.openNewMeetingWith(email);
    });
    document.getElementById("ppl-act-edit")?.addEventListener("click", () => openEditContact(c));
    document.getElementById("ppl-act-delete")?.addEventListener("click", () => confirmDeleteContact(c));
  }

  function renderPeopleCards(rows) {
    elListBody.innerHTML = "";
    if (!selectedAccountId) {
      elListBody.innerHTML =
        '<div class="empty-state">Sign in to a Microsoft account in <strong>File → Account Information</strong> to view People.</div>';
      return;
    }
    if (rows.length === 0) {
      elListBody.innerHTML = `<div class="empty-state">${
        contacts.length === 0 ? "No contacts in this folder yet." : "No contacts match your search."
      }</div>`;
      return;
    }
    for (const c of rows) {
      const row = document.createElement("button");
      row.type = "button";
      row.className = `ppl-row${c.contact_id === selectedContactId ? " selected" : ""}`;
      row.dataset.contactId = c.contact_id;
      const sub = [c.job_title, c.company].filter(Boolean).join(", ") || primaryEmail(c) || primaryPhone(c);
      row.innerHTML = `
        ${avatarMarkup(c, "ppl-avatar-md")}
        <div class="ppl-row-text">
          <div class="ppl-row-name">${escapeHtml(c.display_name || primaryEmail(c) || "(Unnamed)")}</div>
          <div class="ppl-row-sub">${escapeHtml(sub)}</div>
        </div>
      `;
      row.addEventListener("click", () => {
        selectedContactId = c.contact_id;
        renderAll();
      });
      row.addEventListener("dblclick", () => openEditContact(c));
      elListBody.appendChild(row);
    }
  }

  function renderListTable(rows) {
    elListBody.innerHTML = "";
    if (!selectedAccountId) {
      elListBody.innerHTML =
        '<div class="empty-state">Sign in to a Microsoft account in <strong>File → Account Information</strong> to view People.</div>';
      return;
    }
    if (rows.length === 0) {
      elListBody.innerHTML = `<div class="empty-state">${
        contacts.length === 0 ? "No contacts in this folder yet." : "No contacts match your search."
      }</div>`;
      return;
    }

    const table = document.createElement("table");
    table.className = "ppl-table";
    const arrow = (col) => (sortCol === col ? (sortDir === "asc" ? " ↑" : " ↓") : "");
    table.innerHTML = `
      <thead>
        <tr>
          <th data-sort="name">Full Name${arrow("name")}</th>
          <th data-sort="company">Company${arrow("company")}</th>
          <th data-sort="title">Job Title${arrow("title")}</th>
          <th data-sort="email">E-mail${arrow("email")}</th>
          <th data-sort="phone">Phone${arrow("phone")}</th>
        </tr>
      </thead>
      <tbody></tbody>
    `;
    table.querySelectorAll("th[data-sort]").forEach((th) => {
      th.addEventListener("click", () => {
        const col = th.dataset.sort;
        if (sortCol === col) sortDir = sortDir === "asc" ? "desc" : "asc";
        else {
          sortCol = col;
          sortDir = "asc";
        }
        renderAll();
      });
    });

    const tbody = table.querySelector("tbody");
    for (const c of rows) {
      const tr = document.createElement("tr");
      tr.dataset.contactId = c.contact_id;
      if (c.contact_id === selectedContactId) tr.classList.add("selected");
      const em = primaryEmail(c);
      tr.innerHTML = `
        <td class="ppl-td-name">${avatarMarkup(c, "ppl-avatar-sm")}<span>${escapeHtml(c.display_name || em || "(Unnamed)")}</span></td>
        <td>${escapeHtml(c.company || "")}</td>
        <td>${escapeHtml(c.job_title || "")}</td>
        <td>${em ? `<span class="ppl-tbl-email">${escapeHtml(em)}</span>` : ""}</td>
        <td>${escapeHtml(primaryPhone(c))}</td>
      `;
      tr.addEventListener("click", () => {
        selectedContactId = c.contact_id;
        renderAll();
      });
      tr.addEventListener("dblclick", () => openEditContact(c));
      tbody.appendChild(tr);
    }
    elListBody.appendChild(table);
  }

  function renderAll() {
    renderAlphaBar();
    const rows = getFilteredAndSorted();
    if (!selectedContactId || !rows.some((c) => c.contact_id === selectedContactId)) {
      selectedContactId = rows[0]?.contact_id || null;
    }
    elCountBadge.textContent = String(rows.length);
    OO.setItemsStatus(`Contacts: ${rows.length}`);
    updateRibbonState();
    if (viewMode === "list") {
      renderListTable(rows);
    } else {
      renderPeopleCards(rows);
      renderDetailCard();
    }
    queuePhotoLoads(rows).catch(() => {});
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

  async function loadContactFolders() {
    if (!selectedAccountId) {
      folders = [];
      renderFolders();
      return;
    }
    try {
      folders = (await OO.invoke("list_contact_folders", { accountId: selectedAccountId })) || [];
      if (!folders.some((f) => f.folder_id === selectedFolderId)) {
        selectedFolderId = folders[0]?.folder_id || "default";
      }
      renderFolders();
    } catch (e) {
      OO.log(`Could not list contact folders: ${e}`, "warn");
      folders = [{ folder_id: "default", name: "Contacts", is_default: true }];
      selectedFolderId = "default";
      renderFolders();
    }
  }

  async function refreshContacts() {
    if (!selectedAccountId) {
      contacts = [];
      renderAll();
      return;
    }
    if (isLoading) return;
    isLoading = true;
    OO.setStatus("Loading contacts…");
    try {
      contacts =
        (await OO.invoke("fetch_contacts", {
          accountId: selectedAccountId,
          folderId: selectedFolderId === "default" ? null : selectedFolderId,
        })) || [];
      renderAll();
      OO.setStatus(`Loaded ${contacts.length} contact${contacts.length === 1 ? "" : "s"}.`);
    } catch (e) {
      OO.log(`Contacts refresh failed: ${e}`, "err");
      try {
        contacts = (await OO.invoke("get_contacts")) || [];
        renderAll();
      } catch (_) {}
    } finally {
      isLoading = false;
    }
  }

  // ==================== CONTACT EDITOR MODAL ====================
  function showEditorError(msg) {
    if (!msg) {
      elErr.classList.add("hidden");
      elErr.textContent = "";
    } else {
      elErr.classList.remove("hidden");
      elErr.textContent = msg;
    }
  }

  function openNewContact() {
    if (!selectedAccountId) {
      OO.log("Connect a Microsoft account in File → Account Information first.", "warn");
      return;
    }
    editingContact = null;
    displayManuallyEdited = false;
    elModalTitle.textContent = "New Contact";
    elGiven.value = "";
    elSurname.value = "";
    elDisplay.value = "";
    elCompany.value = "";
    elJobTitle.value = "";
    elEmail1.value = "";
    elEmail2.value = "";
    elMobile.value = "";
    elBusiness.value = "";
    elHome.value = "";
    elNotes.value = "";
    btnDelete.classList.add("hidden");
    showEditorError("");
    OO.resetModalPosition(elModal);
    elModal.classList.remove("hidden");
    elGiven.focus();
  }

  function openEditContact(c) {
    if (!c) return;
    editingContact = c;
    displayManuallyEdited = true;
    elModalTitle.textContent = `Contact — ${c.display_name || primaryEmail(c) || "Edit"}`;
    elGiven.value = c.given_name || "";
    elSurname.value = c.surname || "";
    elDisplay.value = c.display_name || "";
    elCompany.value = c.company || "";
    elJobTitle.value = c.job_title || "";
    elEmail1.value = (c.emails && c.emails[0]) || "";
    elEmail2.value = (c.emails && c.emails[1]) || "";
    elMobile.value = c.mobile_phone || "";
    elBusiness.value = (c.business_phones && c.business_phones[0]) || "";
    elHome.value = (c.home_phones && c.home_phones[0]) || "";
    elNotes.value = c.notes || "";
    btnDelete.classList.remove("hidden");
    showEditorError("");
    OO.resetModalPosition(elModal);
    elModal.classList.remove("hidden");
    elDisplay.focus();
  }

  function closeEditor() {
    elModal.classList.add("hidden");
    editingContact = null;
  }

  async function saveContact() {
    const emails = [elEmail1.value.trim(), elEmail2.value.trim()].filter(Boolean);
    const displayName =
      elDisplay.value.trim() || `${elGiven.value.trim()} ${elSurname.value.trim()}`.trim();
    if (!displayName && emails.length === 0) {
      showEditorError("Please enter a name or email address.");
      elGiven.focus();
      return;
    }
    btnSave.disabled = true;
    showEditorError("");
    try {
      const saved = await OO.invoke("save_contact", {
        accountId: selectedAccountId,
        folderId: selectedFolderId === "default" ? null : selectedFolderId,
        contactId: editingContact ? editingContact.contact_id : null,
        input: {
          given_name: elGiven.value.trim(),
          surname: elSurname.value.trim(),
          display_name: displayName,
          company_name: elCompany.value.trim(),
          job_title: elJobTitle.value.trim(),
          emails,
          mobile_phone: elMobile.value.trim(),
          business_phones: elBusiness.value.trim() ? [elBusiness.value.trim()] : [],
          home_phones: elHome.value.trim() ? [elHome.value.trim()] : [],
          personal_notes: elNotes.value,
        },
      });
      selectedContactId = saved?.contact_id || selectedContactId;
      OO.log(editingContact ? `Updated contact "${displayName}".` : `Created contact "${displayName}".`, "ok");
      closeEditor();
      await refreshContacts();
    } catch (e) {
      showEditorError(String(e));
    } finally {
      btnSave.disabled = false;
    }
  }

  async function confirmDeleteContact(c) {
    if (!c) return;
    if (!window.confirm(`Delete contact "${c.display_name || primaryEmail(c) || "(Unnamed)"}"?`)) {
      return;
    }
    try {
      await OO.invoke("delete_contact", {
        accountId: c.account_id || selectedAccountId,
        contactId: c.contact_id,
      });
      OO.log(`Deleted contact "${c.display_name || ""}".`, "warn");
      if (editingContact?.contact_id === c.contact_id) closeEditor();
      await refreshContacts();
    } catch (e) {
      OO.log(`Delete contact failed: ${e}`, "err");
      if (!elModal.classList.contains("hidden")) showEditorError(String(e));
    }
  }

  // ==================== WIRING ====================
  elAcctSelect?.addEventListener("change", async () => {
    selectedAccountId = elAcctSelect.value || null;
    selectedFolderId = "default";
    await loadContactFolders();
    await refreshContacts();
  });

  elSearch?.addEventListener("input", renderAll);

  document.querySelectorAll(".ppl-mode-rib").forEach((b) => {
    b.addEventListener("click", () => {
      viewMode = b.dataset.pplMode;
      localStorage.setItem("oo.ppl.mode", viewMode);
      renderAll();
    });
  });

  document.getElementById("rib-ppl-new")?.addEventListener("click", openNewContact);
  document.getElementById("rib-ppl-email")?.addEventListener("click", () => {
    const sel = getSelectedContact();
    const em = sel ? primaryEmail(sel) : "";
    if (em) OO.openComposeTo(em, selectedAccountId);
  });
  document.getElementById("rib-ppl-meeting")?.addEventListener("click", () => {
    const sel = getSelectedContact();
    const em = sel ? primaryEmail(sel) : "";
    if (em) window.OOCalendar?.openNewMeetingWith(em);
  });
  document.getElementById("rib-ppl-edit")?.addEventListener("click", () => {
    const sel = getSelectedContact();
    if (sel) openEditContact(sel);
  });
  document.getElementById("rib-ppl-delete")?.addEventListener("click", () => {
    const sel = getSelectedContact();
    if (sel) confirmDeleteContact(sel);
  });
  document.getElementById("rib-ppl-refresh")?.addEventListener("click", async () => {
    await loadContactFolders();
    await refreshContacts();
  });

  // Auto-compose Display Name from First + Last while creating
  const syncAutoDisplay = () => {
    if (displayManuallyEdited) return;
    elDisplay.value = `${elGiven.value.trim()} ${elSurname.value.trim()}`.trim();
  };
  elGiven?.addEventListener("input", syncAutoDisplay);
  elSurname?.addEventListener("input", syncAutoDisplay);
  elDisplay?.addEventListener("input", () => {
    displayManuallyEdited = elDisplay.value.trim().length > 0;
  });

  btnSave?.addEventListener("click", saveContact);
  btnDelete?.addEventListener("click", () => {
    if (editingContact) confirmDeleteContact(editingContact);
  });
  document.getElementById("btn-ppl-ed-cancel")?.addEventListener("click", closeEditor);
  document.getElementById("btn-ppl-ed-x")?.addEventListener("click", closeEditor);
  elModal?.addEventListener("click", (e) => {
    if (e.target === elModal) closeEditor();
  });

  window.OOPeople = {
    async onActivate() {
      renderAlphaBar();
      const hasAcct = populateAccountDropdown();
      renderFolders();
      renderAll();
      if (hasAcct) {
        await loadContactFolders();
        await refreshContacts();
      }
    },
    isEditorOpen: () => !elModal.classList.contains("hidden"),
    closeEditor,
  };
})();
