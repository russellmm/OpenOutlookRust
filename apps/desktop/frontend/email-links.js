// Links in a message body. The body is shown in an iframe sandboxed without scripts, popups or navigation, so a
// clicked link would otherwise do nothing: the app catches the click here (the frame is same-origin so this page
// can listen to it) and opens web links in the default browser and mailto: links in a new message. The Rust side
// accepts only http, https and mailto URLs.
function wireEmailFrameLinks(frame, getStoreId) {
  const { invoke } = window.__TAURI__.core;
  const follow = (a) => {
    const url = a.getAttribute("href") || "";
    if (/^mailto:/i.test(url)) {
      const to = decodeURIComponent(url.slice(7).split("?")[0] || "");
      invoke("open_compose_window", {
        storeId: getStoreId() || null,
        draftNid: null,
        mode: null,
        sourceNid: null,
        toEmail: to || null,
      }).catch(() => {});
    } else if (/^https?:/i.test(url)) {
      invoke("open_external_url", { url }).catch(() => {});
    }
  };
  frame.addEventListener("load", () => {
    let doc;
    try {
      doc = frame.contentDocument;
    } catch (_) {
      return;
    }
    if (!doc) return;
    for (const a of doc.querySelectorAll("a[href]")) {
      const url = a.getAttribute("href") || "";
      // show where the link goes, like Outlook does
      if (!a.title) a.title = /^mailto:/i.test(url) ? url.slice(7) : `${url}\nClick to follow link`;
    }
    const onClick = (ev) => {
      // the frame's nodes belong to its own window, so no `instanceof Element` here
      const t = ev.target;
      const a = t && t.nodeType === 1 ? t.closest("a[href]") : t?.parentElement?.closest("a[href]");
      if (!a) return;
      ev.preventDefault();
      if (ev.type === "click" || ev.button === 1) follow(a);
    };
    doc.addEventListener("click", onClick, true);
    doc.addEventListener("auxclick", onClick, true);
  });
}
