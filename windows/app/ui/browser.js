/* Browser fallback bridge: lets the same UI run on Windows (served by the Rust app)
   instead of inside the Android WebView. On Android, window.Android already exists. */
(function () {
  "use strict";
  if (window.Android) return;

  function api(method, args) {
    try {
      const xhr = new XMLHttpRequest();
      xhr.open("POST", "/ui/api", false);
      xhr.setRequestHeader("Content-Type", "application/json");
      xhr.send(JSON.stringify({ method: method, args: args || {} }));
      return JSON.parse(xhr.responseText);
    } catch (e) {
      console.warn("ui api failed", method, e);
      return null;
    }
  }

  function download(path) {
    window.open("/ui/download?path=" + encodeURIComponent(path), "_blank");
  }

  window.Android = {
    getSettings: function () {
      const r = api("getSettings");
      return r ? JSON.stringify(r) : "{}";
    },
    applySettings: function (json) {
      api("applySettings", { json: json });
    },
    pickFiles: function () {
      const input = document.createElement("input");
      input.type = "file";
      input.multiple = true;
      input.style.display = "none";
      document.body.appendChild(input);
      input.onchange = async function () {
        const out = [];
        for (const file of input.files) {
          try {
            const res = await fetch("/ui/upload?name=" + encodeURIComponent(file.name), {
              method: "POST",
              body: file,
            });
            const meta = await res.json();
            out.push({
              name: file.name,
              path: meta.path,
              size: file.size,
              mime: file.type || meta.mime || "application/octet-stream",
            });
          } catch (e) {
            console.warn("upload failed", e);
          }
        }
        input.remove();
        if (out.length && window.onFilesPicked) window.onFilesPicked(out);
      };
      input.click();
    },
    accept: function (id) { api("accept", { sessionId: id }); },
    decline: function (id) { api("decline", { sessionId: id }); },
    send: function (target, files, pin, text) {
      const r = api("send", { target: target, files: files, pin: pin || "", text: text || "" });
      return r && r.jobId ? r.jobId : "";
    },
    cancelSend: function (jobId) { api("cancelSend", { jobId: jobId }); },
    devices: function () {
      const r = api("devices");
      return r ? JSON.stringify(r) : "[]";
    },
    announce: function () { api("announce"); },
    scan: function () { api("scan"); },
    startShare: function (filesJson) {
      const r = api("startShare", { filesJson: filesJson });
      return r ? JSON.stringify(r) : "{}";
    },
    stopShare: function () { api("stopShare"); },
    shareStatus: function () {
      const r = api("shareStatus");
      return r ? JSON.stringify(r) : '{"active":false}';
    },
    receiveLink: function (url, pin) { api("receiveLink", { url: url, pin: pin || "" }); },
    startBrowserReceive: function (pin, autoAccept) {
      const r = api("startBrowserReceive", { pin: pin || "", autoAccept: !!autoAccept });
      return r ? JSON.stringify(r) : "{}";
    },
    updateBrowserReceive: function (pin, autoAccept) {
      const r = api("updateBrowserReceive", { pin: pin || "", autoAccept: !!autoAccept });
      return r ? JSON.stringify(r) : "{}";
    },
    stopBrowserReceive: function () { api("stopBrowserReceive"); },
    browserReceiveStatus: function () {
      const r = api("browserReceiveStatus");
      return r ? JSON.stringify(r) : '{"active":false}';
    },
    openUrl: function (url) { window.open(url, "_blank"); },
    copyText: function (text) {
      try { navigator.clipboard.writeText(text); } catch (e) {}
    },
    shareText: function (text) {
      if (navigator.share) {
        navigator.share({ text: text }).catch(function () {});
      } else {
        try { navigator.clipboard.writeText(text); } catch (e) {}
      }
    },
    openFile: download,
    shareFile: download,
    saveToDownloads: download,
    readTextFile: function (path) {
      const r = api("readTextFile", { path: path });
      return r && r.text != null ? r.text : "";
    },
    setBars: function () {},
    toast: function (m) { console.log(m); },
    getCoreInfo: function () {
      const r = api("getCoreInfo");
      return r ? JSON.stringify(r) : "{}";
    },
    listReceivedFiles: function () {
      const r = api("listReceivedFiles");
      return r ? JSON.stringify(r) : "[]";
    },
  };

  // Forward core events from the Rust server to the UI.
  let pending = [];
  setInterval(function () {
    const events = api("events") || [];
    if (Array.isArray(events)) {
      events.forEach(function (ev) {
        if (window.LS) window.LS.event(ev);
        else pending.push(ev);
      });
    }
    if (window.LS && pending.length) {
      const queued = pending;
      pending = [];
      queued.forEach(function (ev) { window.LS.event(ev); });
    }
  }, 800);
})();
