/* RustySend for Windows - UI logic. Talks to the native Rust core through the platform bridge. */
(function () {
  "use strict";

  const A = window.Android || null;

  const S = {
    tab: "receive",
    settings: {
      alias: "Windows PC",
      ip: "0.0.0.0",
      port: 53317,
      pinEnabled: false,
      pin: "",
      quickSave: false,
      theme: "system",
      version: "1.0.0",
      deviceModel: "",
      saveDir: "",
      fingerprint: "",
    },
    devices: [],
    files: [],
    incoming: null,
    transfer: null,
    received: [],
    history: [],
    pinCtx: null,
    msgTarget: null,
    share: null,
    linkPinTried: false,
    browserReceive: null,
    lastProgress: { bytes: 0, time: 0, speed: 0 },
  };

  const $ = (sel) => document.querySelector(sel);
  const $$ = (sel) => Array.from(document.querySelectorAll(sel));

  function call(name, ...args) {
    if (!A || typeof A[name] !== "function") {
      console.warn("bridge missing:", name);
      return null;
    }
    try {
      return A[name](...args);
    } catch (e) {
      console.warn("bridge error", name, e);
      return null;
    }
  }

  // Uses an async native variant when the platform provides one (Windows),
  // otherwise falls back to the synchronous bridge (Android).
  function callAsync(name, ...args) {
    if (A && typeof A[name + "Async"] === "function") {
      return Promise.resolve(A[name + "Async"](...args));
    }
    return Promise.resolve(call(name, ...args));
  }

  function esc(s) {
    return String(s == null ? "" : s)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function fmtSize(bytes) {
    bytes = Number(bytes) || 0;
    if (bytes < 1000) return bytes + " B";
    const units = ["KB", "MB", "GB", "TB"];
    let v = bytes / 1000;
    let i = 0;
    while (v >= 1000 && i < units.length - 1) {
      v /= 1000;
      i++;
    }
    return (v >= 100 ? v.toFixed(0) : v.toFixed(1)) + " " + units[i];
  }

  function fmtTime(ts) {
    const d = new Date(ts);
    const now = new Date();
    const sameDay = d.toDateString() === now.toDateString();
    if (sameDay) return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    return d.toLocaleDateString([], { month: "short", day: "numeric" }) + " " +
      d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  }

  function iconFor(mime, name) {
    mime = (mime || "").toLowerCase();
    const ext = (String(name || "").split(".").pop() || "").toLowerCase();
    if (mime.startsWith("image/") || ["png", "jpg", "jpeg", "gif", "webp", "svg"].includes(ext)) return "i-image";
    if (mime.startsWith("audio/") || ["mp3", "m4a", "ogg", "wav", "flac"].includes(ext)) return "i-music";
    if (mime.startsWith("video/") || ["mp4", "mkv", "webm", "mov"].includes(ext)) return "i-video";
    if (mime.startsWith("text/") || ["txt", "md", "json", "log", "xml", "csv"].includes(ext)) return "i-text";
    if (mime === "application/pdf" || ext === "pdf") return "i-pdf";
    if (ext === "apk") return "i-apk";
    if (["zip", "rar", "7z", "gz", "tar", "xz"].includes(ext)) return "i-zip";
    return "i-file";
  }

  function deviceIcon(type) {
    switch ((type || "").toLowerCase()) {
      case "mobile": return "i-phone";
      case "web": return "i-globe";
      case "server": return "i-server";
      case "headless": return "i-terminal";
      default: return "i-laptop";
    }
  }

  // ------------------------------------------------------------------ theme

  function applyTheme(theme) {
    if (theme && theme !== "system") {
      document.documentElement.dataset.theme = theme;
    } else {
      delete document.documentElement.dataset.theme;
    }
    call("setBars", theme || "system");
  }

  // ------------------------------------------------------------------ tabs

  function setTab(tab) {
    S.tab = tab;
    $$(".page").forEach((p) => (p.hidden = p.id !== "page-" + tab));
    $$(".bottom-nav button").forEach((b) => b.classList.toggle("active", b.dataset.tab === tab));
    $("#main").scrollTop = 0;
    if (tab === "send") {
      call("announce");
    }
  }

  // ------------------------------------------------------------------ render: devices

  function renderDevices() {
    const list = $("#deviceList");
    const empty = $("#devicesEmpty");
    list.innerHTML = "";
    if (!S.devices.length) {
      empty.hidden = false;
      list.hidden = true;
      return;
    }
    empty.hidden = true;
    list.hidden = false;
    S.devices.forEach((d) => {
      const btn = document.createElement("button");
      btn.className = "device-card";
      btn.dataset.fp = d.fingerprint;
      btn.innerHTML =
        '<span class="device-avatar"><svg><use href="#' + deviceIcon(d.deviceType) + '"/></svg></span>' +
        '<span class="device-alias">' + esc(d.alias) + "</span>" +
        '<span class="device-model">' + esc(d.deviceModel || d.ip || "") + "</span>";
      btn.addEventListener("click", () => onDeviceTap(d.fingerprint));
      list.appendChild(btn);
    });
  }

  function onDeviceTap(fp) {
    const d = S.devices.find((x) => x.fingerprint === fp);
    if (!d) return;
    if (!S.files.length) {
      openMessage(d);
    } else {
      startSend(d, S.files, "", "");
    }
  }

  // ------------------------------------------------------------------ render: selected files

  function renderFiles() {
    const wrap = $("#selectedFiles");
    wrap.innerHTML = "";
    $("#filesEmpty").hidden = S.files.length > 0;
    S.files.forEach((f, idx) => {
      const row = document.createElement("div");
      row.className = "selected-file";
      row.innerHTML =
        '<span class="file-icon"><svg><use href="#' + iconFor(f.mime, f.name) + '"/></svg></span>' +
        '<span class="file-meta"><span class="file-name">' + esc(f.name) + '</span><span class="file-size">' + fmtSize(f.size) + "</span></span>" +
        '<button class="icon-btn small" data-idx="' + idx + '" aria-label="Remove"><svg><use href="#i-close"/></svg></button>';
      row.querySelector("button").addEventListener("click", () => {
        S.files.splice(idx, 1);
        renderFiles();
      });
      wrap.appendChild(row);
    });
  }

  function addFiles(files) {
    (files || []).forEach((f) => {
      if (!f || !f.path) return;
      if (!S.files.some((x) => x.path === f.path)) {
        S.files.push({ path: f.path, name: f.name || "file", mime: f.mime || "application/octet-stream", size: Number(f.size) || 0 });
      }
    });
    renderFiles();
    setTab("send");
  }

  // ------------------------------------------------------------------ render: received

  function renderReceived() {
    const list = $("#receivedList");
    list.innerHTML = "";
    $("#receivedEmpty").hidden = S.received.length > 0;
    S.received.forEach((f, idx) => {
      const row = document.createElement("div");
      row.className = "file-item";
      row.innerHTML =
        '<span class="file-icon"><svg><use href="#' + iconFor(f.fileType, f.fileName) + '"/></svg></span>' +
        '<span class="file-meta"><span class="file-name">' + esc(f.fileName) + '</span><span class="file-size">' + fmtSize(f.size) + "</span></span>" +
        '<span class="file-actions">' +
        '<button class="icon-btn" data-act="open" aria-label="Open"><svg><use href="#i-open"/></svg></button>' +
        '<button class="icon-btn" data-act="share" aria-label="Share"><svg><use href="#i-share"/></svg></button>' +
        '<button class="icon-btn" data-act="save" aria-label="Save"><svg><use href="#i-save"/></svg></button>' +
        "</span>";
      row.querySelectorAll("button[data-act]").forEach((b) => {
        b.addEventListener("click", () => {
          const act = b.dataset.act;
          if (act === "open") {
            if ((f.fileType || "").startsWith("text/") || /\.(txt|md|json|log)$/i.test(f.fileName)) {
              openText(f);
            } else {
              call("openFile", f.path);
            }
          } else if (act === "share") {
            call("shareFile", f.path);
          } else if (act === "save") {
            call("saveToDownloads", f.path, f.fileName, f.fileType || "application/octet-stream");
          }
        });
      });
      list.appendChild(row);
    });
  }

  function openText(f) {
    callAsync("readTextFile", f.path).then((body) => {
      $("#textTitle").textContent = f.fileName;
      $("#textBody").textContent = body == null || body === "" ? "(empty file)" : body;
      showOverlay("#textOverlay");
    });
  }

  // ------------------------------------------------------------------ overlays

  const OVERLAY_ORDER = ["#confirmOverlay", "#textOverlay", "#historyOverlay", "#messageOverlay", "#linkOverlay", "#receiveLinkOverlay", "#pinOverlay", "#transferOverlay", "#incomingOverlay"];

  function showOverlay(sel) {
    $(sel).hidden = false;
  }

  function hideOverlay(sel) {
    $(sel).hidden = true;
  }

  function handleBack() {
    for (const sel of OVERLAY_ORDER) {
      const el = $(sel);
      if (el && !el.hidden) {
        if (sel === "#incomingOverlay" && S.incoming) {
          declineIncoming();
        } else if (sel === "#receiveLinkOverlay") {
          closeReceiveLink();
        } else {
          hideOverlay(sel);
        }
        return true;
      }
    }
    return false;
  }

  let toastTimer = null;
  function toast(msg) {
    const el = $("#toast");
    el.textContent = msg;
    el.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (el.hidden = true), 2600);
  }

  // ------------------------------------------------------------------ incoming

  function showIncoming(ev) {
    S.incoming = ev;
    S.linkPinTried = false;
    $("#incomingTitle").textContent = ev.mode === "link" ? "Incoming files via link" : ev.mode === "browser" ? "Incoming from browser" : "Incoming files";
    $("#incomingFrom").textContent = "from " + (ev.from && ev.from.alias ? ev.from.alias : "Unknown");
    const files = $("#incomingFiles");
    files.innerHTML = "";
    (ev.files || []).forEach((f) => {
      const row = document.createElement("div");
      row.className = "file-item";
      row.innerHTML =
        '<span class="file-icon"><svg><use href="#' + iconFor(f.fileType, f.fileName) + '"/></svg></span>' +
        '<span class="file-meta"><span class="file-name">' + esc(f.fileName) + '</span><span class="file-size">' + fmtSize(f.size) + "</span></span>";
      files.appendChild(row);
    });
    showOverlay("#incomingOverlay");
    renderIncomingBanner();
  }

  function renderIncomingBanner() {
    const wrap = $("#incomingCard");
    if (!S.incoming) {
      wrap.innerHTML = "";
      return;
    }
    const ev = S.incoming;
    wrap.innerHTML =
      '<div class="incoming-banner">' +
      '<span class="peer-avatar"><svg><use href="#i-phone"/></svg></span>' +
      '<span class="info"><span class="title">Incoming from ' + esc(ev.from && ev.from.alias ? ev.from.alias : "Unknown") + "</span>" +
      '<span class="sub">' + (ev.files || []).length + " file(s) · " + fmtSize(ev.totalSize) + "</span></span>" +
      '<button class="mini-btn accept">Accept</button>' +
      '<button class="mini-btn decline">Decline</button>' +
      "</div>";
    wrap.querySelector(".accept").addEventListener("click", acceptIncoming);
    wrap.querySelector(".decline").addEventListener("click", declineIncoming);
  }

  function acceptIncoming() {
    if (!S.incoming) return;
    const ev = S.incoming;
    call("accept", ev.sessionId);
    hideOverlay("#incomingOverlay");
    openTransfer({
      direction: "receive",
      sessionId: ev.sessionId,
      peer: ev.from && ev.from.alias ? ev.from.alias : "Device",
      total: ev.totalSize || 0,
    });
    S.incoming = null;
    renderIncomingBanner();
  }

  function declineIncoming() {
    if (!S.incoming) return;
    call("decline", S.incoming.sessionId);
    S.incoming = null;
    hideOverlay("#incomingOverlay");
    renderIncomingBanner();
    toast("Transfer declined");
  }

  // ------------------------------------------------------------------ transfer

  function openTransfer(t) {
    S.transfer = t;
    S.lastProgress = { bytes: 0, time: Date.now(), speed: 0 };
    const receive = t.direction === "receive";
    $("#transferTitle").textContent = receive ? "Receiving…" : t.text ? "Sending message…" : "Sending…";
    $("#transferPeer").textContent = (receive ? "from " : "to ") + (t.peer || "Device");
    $("#transferAvatar").innerHTML = '<svg><use href="#' + (receive ? "i-receive" : "i-send") + '"/></svg>';
    $("#progressBar").style.width = "0%";
    $("#progressPercent").textContent = "0%";
    $("#progressSpeed").textContent = "";
    $("#progressFile").textContent = receive ? "Starting…" : "Waiting for the other device…";
    $("#cancelTransferBtn").textContent = "Cancel";
    showOverlay("#transferOverlay");
  }

  function updateProgress(ev) {
    if (!S.transfer) return;
    const total = Number(ev.overallTotal) || S.transfer.total || 0;
    const done = Number(ev.overallTransferred) || 0;
    const pct = total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0;
    $("#progressBar").style.width = pct + "%";
    $("#progressPercent").textContent = pct + "%";
    $("#progressFile").textContent = ev.fileName || "";
    const now = Date.now();
    const dt = (now - S.lastProgress.time) / 1000;
    if (dt >= 0.3 && done >= S.lastProgress.bytes) {
      const inst = (done - S.lastProgress.bytes) / dt;
      S.lastProgress.speed = S.lastProgress.speed ? S.lastProgress.speed * 0.6 + inst * 0.4 : inst;
      S.lastProgress.bytes = done;
      S.lastProgress.time = now;
    }
    if (S.lastProgress.speed > 0) {
      $("#progressSpeed").textContent = fmtSize(S.lastProgress.speed) + "/s";
    }
  }

  function closeTransfer() {
    S.transfer = null;
    hideOverlay("#transferOverlay");
  }

  // ------------------------------------------------------------------ send

  function startSend(device, files, pin, text) {
    const filesJson = JSON.stringify(
      (files || []).map((f) => ({ path: f.path, name: f.name, mime: f.mime, size: f.size }))
    );
    const total = (files || []).reduce((n, f) => n + (Number(f.size) || 0), 0);
    openTransfer({ direction: "send", peer: device.alias, files: files, total: total, text: !!text });
    const jobId = call("send", device.fingerprint, filesJson, pin || "", text || "");
    if (S.transfer) {
      S.transfer.jobId = jobId;
      S.transfer.targetFp = device.fingerprint;
      S.transfer.filesJson = filesJson;
      S.transfer.text = text || "";
    }
  }

  function openMessage(device) {
    S.msgTarget = device;
    $("#messageTarget").textContent = "to " + device.alias;
    $("#messageInput").value = "";
    showOverlay("#messageOverlay");
    setTimeout(() => $("#messageInput").focus(), 150);
  }

  function sendMessage() {
    const text = $("#messageInput").value.trim();
    if (!text) return toast("Type a message first");
    if (!S.msgTarget) return;
    hideOverlay("#messageOverlay");
    startSend(S.msgTarget, [], "", text);
  }

  function startShareLink() {
    if (!S.files.length) return toast("Select files first");
    const payload = JSON.stringify(
      S.files.map((f) => ({ path: f.path, name: f.name, mime: f.mime, size: f.size }))
    );
    callAsync("startShare", payload).then((raw) => {
      let res = null;
      try {
        res = JSON.parse(raw);
      } catch (e) {}
      if (!res || !res.url) return toast("Could not start link sharing");
      S.share = res;
      $("#shareUrlBox").textContent = res.url;
      $("#shareQr").innerHTML = res.qrSvg || "";
      showOverlay("#linkOverlay");
    });
  }

  function renderBrowserReceive(status) {
    S.browserReceive = status || null;
    const list = $("#receiveUrlList");
    list.innerHTML = "";
    const urls = (status && status.urls) || [];
    if (!urls.length) {
      list.innerHTML = '<p class="hint">No network address found. Connect to Wi-Fi.</p>';
      return;
    }
    urls.forEach((u) => {
      const row = document.createElement("div");
      row.className = "url-row";
      row.innerHTML =
        '<div class="url-main"><span class="url-text">' + esc(u.url) + "</span>" +
        '<span class="url-actions">' +
        '<button class="icon-btn small" data-act="copy" aria-label="Copy"><svg><use href="#i-copy"/></svg></button>' +
        '<button class="icon-btn small" data-act="qr" aria-label="QR"><svg><use href="#i-qr"/></svg></button>' +
        '<button class="icon-btn small" data-act="open" aria-label="Open"><svg><use href="#i-open"/></svg></button>' +
        "</span></div>" +
        '<div class="url-qr" hidden>' + (u.qrSvg || "") + "</div>";
      row.querySelector('[data-act="copy"]').addEventListener("click", () => {
        call("copyText", u.url);
        toast("Link copied");
      });
      row.querySelector('[data-act="qr"]').addEventListener("click", () => {
        const q = row.querySelector(".url-qr");
        q.hidden = !q.hidden;
      });
      row.querySelector('[data-act="open"]').addEventListener("click", () => call("openUrl", u.url));
      list.appendChild(row);
    });
  }

  function openReceiveLink() {
    $("#receiveLinkInput").value = "";
    $("#linkPinInput").value = "";
    $("#requirePin").checked = false;
    $("#linkPinField").hidden = true;
    $("#autoAccept").checked = false;
    callAsync("startBrowserReceive", "", false).then((raw) => {
      let status = {};
      try {
        status = JSON.parse(raw);
      } catch (e) {}
      renderBrowserReceive(status);
      showOverlay("#receiveLinkOverlay");
    });
  }

  function updateBrowserReceive() {
    const auto = $("#autoAccept").checked;
    const pinOn = $("#requirePin").checked;
    $("#linkPinField").hidden = !pinOn;
    let pin = "";
    if (pinOn) {
      pin = $("#linkPinInput").value.trim();
      if (!/^\d{4,6}$/.test(pin)) {
        pin = String(Math.floor(1000 + Math.random() * 9000));
        $("#linkPinInput").value = pin;
      }
    }
    callAsync("updateBrowserReceive", pin, auto).then((raw) => {
      let status = {};
      try {
        status = JSON.parse(raw);
      } catch (e) {}
      renderBrowserReceive(status);
    });
  }

  function closeReceiveLink() {
    call("stopBrowserReceive");
    hideOverlay("#receiveLinkOverlay");
  }

  function openPin(ctx) {
    S.pinCtx = ctx;
    $("#pinTarget").textContent = (ctx.alias || "Device") + " requires a pin";
    $("#pinInput").value = "";
    $("#pinError").hidden = !ctx.wrong;
    showOverlay("#pinOverlay");
    setTimeout(() => $("#pinInput").focus(), 150);
  }

  function submitPin() {
    const pin = $("#pinInput").value.trim();
    if (!pin) return;
    const ctx = S.pinCtx;
    if (!ctx) return;
    hideOverlay("#pinOverlay");
    if (ctx.kind === "link") {
      S.linkPinTried = true;
      call("receiveLink", ctx.url, pin);
      toast("Connecting to link…");
      return;
    }
    const dev = S.devices.find((d) => d.fingerprint === ctx.fp) || { fingerprint: ctx.fp, alias: ctx.alias };
    startSend(dev, ctx.files || [], pin, ctx.text || "");
  }

  // ------------------------------------------------------------------ history

  function loadHistory() {
    try {
      return JSON.parse(localStorage.getItem("rustysend_history") || "[]");
    } catch (e) {
      return [];
    }
  }

  function addHistory(entry) {
    S.history.unshift(entry);
    S.history = S.history.slice(0, 100);
    try {
      localStorage.setItem("rustysend_history", JSON.stringify(S.history));
    } catch (e) {}
    renderHistory();
  }

  function renderHistory() {
    const list = $("#historyList");
    list.innerHTML = "";
    $("#historyEmpty").hidden = S.history.length > 0;
    S.history.forEach((h) => {
      const row = document.createElement("div");
      row.className = "history-item";
      const recv = h.direction === "receive";
      row.innerHTML =
        '<span class="file-icon"><svg><use href="#' + (recv ? "i-receive" : "i-send") + '"/></svg></span>' +
        '<span class="history-meta"><span class="history-title">' + esc(h.peer || "Device") + "</span>" +
        '<span class="history-sub">' + (recv ? "Received" : "Sent") + " · " + esc((h.files || []).join(", ")) + "</span></span>" +
        '<span class="history-time">' + fmtTime(h.time) + "</span>";
      list.appendChild(row);
    });
  }

  // ------------------------------------------------------------------ events from the Rust core

  const LS = {
    event(ev) {
      if (!ev || typeof ev !== "object") return;
      switch (ev.type) {
        case "devices":
          S.devices = ev.devices || [];
          renderDevices();
          break;
        case "incoming":
          showIncoming(ev);
          break;
        case "session-decided":
          if (!ev.accepted) {
            if (S.incoming && S.incoming.sessionId === ev.sessionId) {
              S.incoming = null;
              renderIncomingBanner();
              hideOverlay("#incomingOverlay");
            }
          }
          break;
        case "progress":
          if (S.transfer) updateProgress(ev);
          break;
        case "finished":
          onReceiveFinished(ev);
          break;
        case "receive-cancelled":
          if (S.transfer) {
            closeTransfer();
            toast("Transfer cancelled");
          }
          break;
        case "send-accepted":
          if (S.transfer) {
            S.transfer.sessionId = ev.sessionId;
            $("#progressFile").textContent = "Starting…";
          }
          break;
        case "send-finished":
          closeTransfer();
          toast("Sent to " + (ev.target || "device"));
          addHistory({
            time: Date.now(),
            direction: "send",
            peer: ev.target || "Device",
            files: (ev.files || []).map((f) => f.fileName),
          });
          S.files = [];
          renderFiles();
          break;
        case "send-declined":
          closeTransfer();
          toast((ev.target || "Device") + " declined");
          addHistory({ time: Date.now(), direction: "send", peer: ev.target || "Device", files: ["Declined"] });
          break;
        case "send-busy":
          closeTransfer();
          toast("Device is busy with another transfer");
          break;
        case "send-need-pin":
          if (S.transfer) {
            const t = S.transfer;
            closeTransfer();
            openPin({
              fp: t.targetFp,
              alias: ev.target || t.peer,
              files: t.files,
              text: t.text,
              wrong: false,
            });
          }
          break;
        case "send-cancelled":
          closeTransfer();
          toast("Transfer cancelled");
          break;
        case "link-need-pin":
          openPin({ kind: "link", url: ev.url, alias: "Link", wrong: S.linkPinTried });
          break;
        case "link-declined":
          toast("The link is no longer being shared");
          break;
        case "error":
          closeTransfer();
          toast(ev.message || "Something went wrong");
          break;
      }
    },
  };
  window.LS = LS;

  function onReceiveFinished(ev) {
    const files = ev.files || [];
    files.forEach((f) => S.received.unshift(f));
    renderReceived();
    if (S.transfer) closeTransfer();
    addHistory({
      time: Date.now(),
      direction: "receive",
      peer: ev.peer || "Device",
      files: files.map((f) => f.fileName),
    });
    if (S.settings.quickSave) {
      files.forEach((f) => call("saveToDownloads", f.path, f.fileName, f.fileType || "application/octet-stream"));
    }
    toast(files.length === 1 ? "Received " + files[0].fileName : "Received " + files.length + " files");
  }

  // ------------------------------------------------------------------ settings form

  function fillSettingsForm() {
    const s = S.settings;
    $("#setAlias").value = s.alias || "";
    $("#setPinEnabled").checked = !!s.pinEnabled;
    $("#setPin").value = s.pin || "";
    $("#pinField").hidden = !s.pinEnabled;
    $("#setQuickSave").checked = !!s.quickSave;
    $("#setEncryption").checked = s.encryption !== false;
    $("#setPort").value = s.port || 53317;
    $("#setTheme").value = s.theme || "system";
    $("#aboutVersion").textContent = s.version || "1.0.0";
    $("#aboutIp").textContent = s.ip || "0.0.0.0";
    $("#aboutFp").textContent = s.fingerprint || "–";
    $("#aboutProtocol").textContent = "Protocol v2.2 · " + (s.encryption !== false ? "HTTPS" : "HTTP");
    updateIdentity();
  }

  function updateIdentity() {
    $("#receiveName").textContent = S.settings.alias || "Windows PC";
    $("#receiveIp").textContent = S.settings.ip && S.settings.ip !== "0.0.0.0"
      ? "Visible at " + S.settings.ip + ":" + (S.settings.port || 53317)
      : "Visible on your network";
  }

  function saveSettings() {
    const pinEnabled = $("#setPinEnabled").checked;
    const pin = $("#setPin").value.trim();
    if (pinEnabled && !/^\d{4,6}$/.test(pin)) {
      toast("Pin must be 4-6 digits");
      return;
    }
    const newPort = parseInt($("#setPort").value, 10) || 53317;
    const portChanged = newPort !== S.settings.port;
    const theme = $("#setTheme").value;
    const next = Object.assign({}, S.settings, {
      alias: $("#setAlias").value.trim() || "Windows PC",
      pinEnabled: pinEnabled,
      pin: pin,
      quickSave: $("#setQuickSave").checked,
      encryption: $("#setEncryption").checked,
      port: newPort,
      theme: theme,
    });
    S.settings = next;
    call("applySettings", JSON.stringify(next));
    applyTheme(theme);
    updateIdentity();
    $("#pinField").hidden = !pinEnabled;
    $("#portHint").hidden = !portChanged;
    $("#aboutProtocol").textContent = "Protocol v2.2 · " + (next.encryption ? "HTTPS" : "HTTP");
    toast(portChanged ? "Saved. Port changes apply after restart." : "Settings saved");
  }

  // ------------------------------------------------------------------ callbacks from the Android shell

  window.onFilesPicked = function (files) {
    addFiles(files);
    if (files && files.length) toast(files.length + " file(s) added");
  };

  window.onShareFiles = function (files) {
    addFiles(files);
  };

  window.handleBack = handleBack;

  // ------------------------------------------------------------------ boot

  function boot() {
    const raw = call("getSettings");
    if (raw) {
      try {
        S.settings = JSON.parse(raw);
      } catch (e) {}
    }
    S.history = loadHistory();
    applyTheme(S.settings.theme);
    fillSettingsForm();
    const coreInfo = call("getCoreInfo");
    if (coreInfo) {
      try {
        const ci = JSON.parse(coreInfo);
        if (ci.fingerprint) {
          S.settings.fingerprint = ci.fingerprint;
          $("#aboutFp").textContent = ci.fingerprint;
        }
        if (ci.protocol) {
          $("#aboutProtocol").textContent = "Protocol v2.2 · " + String(ci.protocol).toUpperCase();
        }
      } catch (e) {}
    }
    renderDevices();
    renderFiles();
    const existing = call("listReceivedFiles");
    if (existing) {
      try {
        S.received = JSON.parse(existing);
      } catch (e) {}
    }
    renderReceived();
    renderHistory();

    $$(".bottom-nav button").forEach((b) => b.addEventListener("click", () => setTab(b.dataset.tab)));
    $("#historyBtn").addEventListener("click", () => showOverlay("#historyOverlay"));
    $("#historyCloseBtn").addEventListener("click", () => hideOverlay("#historyOverlay"));
    $("#clearHistoryBtn").addEventListener("click", () => {
      S.history = [];
      try { localStorage.removeItem("rustysend_history"); } catch (e) {}
      renderHistory();
    });
    $("#rescanBtn").addEventListener("click", () => { call("announce"); call("scan"); toast("Scanning the network…"); });
    $("#scanBtn").addEventListener("click", () => { call("announce"); call("scan"); toast("Scanning the network…"); });
    $("#refreshBtn").addEventListener("click", () => { call("announce"); call("scan"); toast("Scanning the network…"); });
    $("#addFilesBtn").addEventListener("click", () => call("pickFiles"));
    $("#messageBtn").addEventListener("click", () => {
      if (S.devices.length === 1) openMessage(S.devices[0]);
      else if (!S.devices.length) toast("No devices nearby yet");
      else toast("Tap a nearby device to send it a message");
    });
    $("#acceptBtn").addEventListener("click", acceptIncoming);
    $("#declineBtn").addEventListener("click", declineIncoming);
    $("#cancelTransferBtn").addEventListener("click", () => {
      const t = S.transfer;
      if (!t) return;
      if (t.direction === "receive") {
        call("decline", t.sessionId);
      } else if (t.jobId) {
        call("cancelSend", t.jobId);
      }
      closeTransfer();
    });
    $("#pinOkBtn").addEventListener("click", submitPin);
    $("#pinInput").addEventListener("keydown", (e) => { if (e.key === "Enter") submitPin(); });
    $("#pinCancelBtn").addEventListener("click", () => hideOverlay("#pinOverlay"));
    $("#messageSendBtn").addEventListener("click", sendMessage);
    $("#messageCancelBtn").addEventListener("click", () => hideOverlay("#messageOverlay"));
    $("#shareLinkBtn").addEventListener("click", startShareLink);
    $("#copyLinkBtn").addEventListener("click", () => {
      if (S.share && S.share.url) {
        call("copyText", S.share.url);
        toast("Link copied");
      }
    });
    $("#shareLinkBtn2").addEventListener("click", () => {
      if (S.share && S.share.url) call("shareText", S.share.url);
    });
    $("#stopShareBtn").addEventListener("click", () => {
      call("stopShare");
      hideOverlay("#linkOverlay");
      S.share = null;
      toast("Link sharing stopped");
    });
    $("#receiveLinkBtn").addEventListener("click", openReceiveLink);
    $("#receiveLinkDone").addEventListener("click", closeReceiveLink);
    $("#autoAccept").addEventListener("change", updateBrowserReceive);
    $("#requirePin").addEventListener("change", updateBrowserReceive);
    $("#linkPinInput").addEventListener("change", updateBrowserReceive);
    $("#receiveLinkOk").addEventListener("click", () => {
      const url = $("#receiveLinkInput").value.trim();
      if (!url) return toast("Paste a link first");
      call("receiveLink", url, "");
      toast("Connecting to link…");
    });
    $("#textCloseBtn").addEventListener("click", () => hideOverlay("#textOverlay"));
    $("#setPinEnabled").addEventListener("change", (e) => ($("#pinField").hidden = !e.target.checked));
    $("#setTheme").addEventListener("change", (e) => applyTheme(e.target.value));
    $$(".about-link").forEach((a) =>
      a.addEventListener("click", () => call("openUrl", a.dataset.url))
    );
    $("#saveSettingsBtn").addEventListener("click", saveSettings);
    $("#confirmYesBtn").addEventListener("click", () => {
      hideOverlay("#confirmOverlay");
      if (S.confirmCb) S.confirmCb();
      S.confirmCb = null;
    });
    $("#confirmNoBtn").addEventListener("click", () => { hideOverlay("#confirmOverlay"); S.confirmCb = null; });

    call("announce");
  }

  document.addEventListener("DOMContentLoaded", boot);
})();
