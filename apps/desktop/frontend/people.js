// Classic Microsoft Outlook People (Contacts) workspace (Phase E — Rust view & photo cache backed)
(function initOutlookPeople() {
  const OO = window.OO;
  if (!OO) return;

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

  // State (filtering, accent-folded sorting, A-Z jump index & photo batching live in Rust)
  let viewMode = "people"; // "people" | "list"
  let selectedAccountId = null;
  let folders = [];
  let selectedFolderId = "default";
  let contacts = [];
  let arrangedRows = []; // ContactViewRow[]
  let alphaJumpMap = {};
  let selectedContactId = null;
  let sortCol = "name";
  let sortDir = "asc";
  let editingContact = null;
  let displayManuallyEdited = false;
  let isLoading = false;
  let renderSeq = 0;
  const loadedPhotos = new Map(); // photo_key -> dataUrl | null (populated in batch from Rust cache)

  function escapeHtml(s) {
    return String(s || "")
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;");
  }

  function avatarMarkup(row, sizeClass) {
    const cached = loadedPhotos.get(row.photo_key);
    const keyEsc = escapeHtml(row.photo_key);
    if (cached) {
      return `<div class="ppl-avatar ${sizeClass}" data-photo-key="${keyEsc}" style="background:${row.avatar_color};"><img src="${cached}" alt=""></div>`;
    }
    return `<div class="ppl-avatar ${sizeClass}" data-photo-key="${keyEsc}" style="background:${row.avatar_color};">${escapeHtml(row.avatar_initials)}</div>`;
  }

  async function loadPhotosBatch(rows) {
    if (!selectedAccountId || rows.length === 0) return;
    const ids = rows
      .filter((r) => r.contact.contact_id && !loadedPhotos.has(r.photo_key))
      .slice(0, 40)
      .map((r) => r.contact.contact_id);
    if (ids.length === 0) return;
    try {
      const map = await OO.invoke("fetch_contact_photos_batch", {
        accountId: selectedAccountId,
        contactIds: ids,
      });
      for (const [k, dataUrl] of Object.entries(map || {})) {
        loadedPhotos.set(k, dataUrl || null);
        if (dataUrl) {
          document.querySelectorAll(`[data-photo-key="${CSS.escape(k)}"]`).forEach((el) => {
            el.innerHTML = `<img src="${dataUrl}" alt="">`;
          });
        }
      }
    } catch (_) {}
  }

  function getSelectedRow() {
    return arrangedRows.find((r) => r.contact.contact_id === selectedContactId) || null;
  }

  function updateRibbonState() {
    document.querySelectorAll(".ppl-mode-rib").forEach((b) => {
      b.classList.toggle("active", b.dataset.pplMode === viewMode);
    });
    elWorkspace.classList.toggle("is-list-mode", viewMode === "list");
    elDetailPane.classList.toggle("hidden", viewMode === "list");

    const sel = getSelectedRow();
    const hasEmail = Boolean(sel && sel.primary_email);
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

  async function jumpToLetter(ch) {
    const targetId = alphaJumpMap[ch];
    if (!targetId) return;
    selectedContactId = targetId;
    await renderAll();
    const rowEl = elListBody.querySelector(`[data-contact-id="${CSS.escape(targetId)}"]`);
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
    const sel = getSelectedRow();
    if (!sel) {
      elDetailBody.innerHTML = `
        <div class="ppl-detail-empty">
          <svg class="ic" style="width:44px;height:44px;opacity:0.3;" viewBox="0 0 24 24"><path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/></svg>
          <div>Select a contact to view details</div>
        </div>`;
      return;
    }
    const c = sel.contact;
    const email = sel.primary_email;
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
        ${avatarMarkup(sel, "ppl-avatar-lg")}
        <div class="ppl-hero-info">
          <h2 class="ppl-hero-name">${escapeHtml(c.display_name || email || "(Unnamed)")}</h2>
          ${sel.subtitle ? `<div class="ppl-hero-sub">${escapeHtml(sel.subtitle)}</div>` : ""}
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
    document.getElementById("ppl-act-edit")?.addEventListener("click", () => openEditContact(sel));
    document.getElementById("ppl-act-delete")?.addEventListener("click", () => confirmDeleteContact(sel));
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
    for (const r of rows) {
      const c = r.contact;
      const row = document.createElement("button");
      row.type = "button";
      row.className = `ppl-row${c.contact_id === selectedContactId ? " selected" : ""}`;
      row.dataset.contactId = c.contact_id;
      row.innerHTML = `
        ${avatarMarkup(r, "ppl-avatar-md")}
        <div class="ppl-row-text">
          <div class="ppl-row-name">${escapeHtml(c.display_name || r.primary_email || "(Unnamed)")}</div>
          <div class="ppl-row-sub">${escapeHtml(r.list_subtitle)}</div>
        </div>
      `;
      row.addEventListener("click", () => {
        selectedContactId = c.contact_id;
        renderAll();
      });
      row.addEventListener("dblclick", () => openEditContact(r));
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
    for (const r of rows) {
      const c = r.contact;
      const tr = document.createElement("tr");
      tr.dataset.contactId = c.contact_id;
      if (c.contact_id === selectedContactId) tr.classList.add("selected");
      const em = r.primary_email;
      tr.innerHTML = `
        <td class="ppl-td-name">${avatarMarkup(r, "ppl-avatar-sm")}<span>${escapeHtml(c.display_name || em || "(Unnamed)")}</span></td>
        <td>${escapeHtml(c.company || "")}</td>
        <td>${escapeHtml(c.job_title || "")}</td>
        <td>${em ? `<span class="ppl-tbl-email">${escapeHtml(em)}</span>` : ""}</td>
        <td>${escapeHtml(r.primary_phone)}</td>
      `;
      tr.addEventListener("click", () => {
        selectedContactId = c.contact_id;
        renderAll();
      });
      tr.addEventListener("dblclick", () => openEditContact(r));
      tbody.appendChild(tr);
    }
    elListBody.appendChild(table);
  }

  async function renderAll() {
    renderAlphaBar();
    const seq = ++renderSeq;
    let view;
    try {
      view = await OO.invoke("arrange_contacts_view", {
        accountId: selectedAccountId,
        contacts,
        opts: {
          query: elSearch?.value || "",
          sort_col: sortCol,
          sort_dir: sortDir,
        },
      });
    } catch (e) {
      OO.log(`Contacts view failed: ${e}`, "err");
      return;
    }
    if (seq !== renderSeq) return;
    arrangedRows = view.rows || [];
    alphaJumpMap = view.alpha_jump || {};
    if (!selectedContactId || !arrangedRows.some((r) => r.contact.contact_id === selectedContactId)) {
      selectedContactId = arrangedRows[0]?.contact?.contact_id || null;
    }
    elCountBadge.textContent = String(arrangedRows.length);
    OO.setItemsStatus(`Contacts: ${arrangedRows.length}`);
    updateRibbonState();
    if (viewMode === "list") {
      renderListTable(arrangedRows);
    } else {
      renderPeopleCards(arrangedRows);
      renderDetailCard();
    }
    loadPhotosBatch(arrangedRows).catch(() => {});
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
      await renderAll();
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
      await renderAll();
      OO.setStatus(`Loaded ${contacts.length} contact${contacts.length === 1 ? "" : "s"}.`);
    } catch (e) {
      OO.log(`Contacts refresh failed: ${e}`, "err");
      try {
        contacts = (await OO.invoke("get_contacts")) || [];
        await renderAll();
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

  function openEditContact(row) {
    if (!row) return;
    const c = row.contact;
    editingContact = c;
    displayManuallyEdited = true;
    elModalTitle.textContent = `Contact — ${c.display_name || row.primary_email || "Edit"}`;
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
          display_name: elDisplay.value.trim(),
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
      OO.log(
        editingContact
          ? `Updated contact "${saved.display_name}".`
          : `Created contact "${saved.display_name}".`,
        "ok"
      );
      closeEditor();
      await refreshContacts();
    } catch (e) {
      showEditorError(String(e));
    } finally {
      btnSave.disabled = false;
    }
  }

  async function confirmDeleteContact(row) {
    if (!row) return;
    const c = row.contact || row;
    const label = c.display_name || row.primary_email || "(Unnamed)";
    if (!window.confirm(`Delete contact "${label}"?`)) {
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

  elSearch?.addEventListener("input", () => renderAll());

  document.querySelectorAll(".ppl-mode-rib").forEach((b) => {
    b.addEventListener("click", () => {
      viewMode = b.dataset.pplMode;
      OO.invoke("update_ui_state", { patch: { people_mode: viewMode } }).catch(() => {});
      renderAll();
    });
  });

  document.getElementById("rib-ppl-new")?.addEventListener("click", openNewContact);
  document.getElementById("rib-ppl-email")?.addEventListener("click", () => {
    const sel = getSelectedRow();
    if (sel?.primary_email) OO.openComposeTo(sel.primary_email, selectedAccountId);
  });
  document.getElementById("rib-ppl-meeting")?.addEventListener("click", () => {
    const sel = getSelectedRow();
    if (sel?.primary_email) window.OOCalendar?.openNewMeetingWith(sel.primary_email);
  });
  document.getElementById("rib-ppl-edit")?.addEventListener("click", () => {
    const sel = getSelectedRow();
    if (sel) openEditContact(sel);
  });
  document.getElementById("rib-ppl-delete")?.addEventListener("click", () => {
    const sel = getSelectedRow();
    if (sel) confirmDeleteContact(sel);
  });
  document.getElementById("rib-ppl-refresh")?.addEventListener("click", async () => {
    await loadContactFolders();
    await refreshContacts();
  });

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
    if (editingContact) confirmDeleteContact({ contact: editingContact, primary_email: editingContact.emails?.[0] || "" });
  });
  document.getElementById("btn-ppl-ed-cancel")?.addEventListener("click", closeEditor);
  document.getElementById("btn-ppl-ed-x")?.addEventListener("click", closeEditor);
  elModal?.addEventListener("click", (e) => {
    if (e.target === elModal) closeEditor();
  });

  window.OOPeople = {
    async onActivate() {
      try {
        const ui = await OO.invoke("get_ui_state");
        if (ui?.people_mode) viewMode = ui.people_mode;
      } catch (_) {}
      renderAlphaBar();
      const hasAcct = populateAccountDropdown();
      renderFolders();
      await renderAll();
      if (hasAcct) {
        await loadContactFolders();
        await refreshContacts();
      }
    },
    isEditorOpen: () => !elModal.classList.contains("hidden"),
    closeEditor,
  };
})();
