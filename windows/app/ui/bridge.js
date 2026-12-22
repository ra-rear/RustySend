/* Windows native bridge: exposes the same window.Android API as the Android shell. */
(function () {
  "use strict";

  const INIT = window.__BRIDGE_INIT__ || {};
  const pending = {};
  let seq = 0;

  function post(msg) {
    try {
      window.ipc.postMessage(JSON.stringify(msg));
    } catch (e) {
      console.warn("ipc unavailable", e);
    }
  }

  window.onerror = function (msg, src, line, col) {
    post({ method: "jsError", args: [String(msg), String(src || ""), line || 0, col || 0] });
    return false;
  };
  window.addEventListener("unhandledrejection", function (e) {
    post({ method: "jsError", args: ["unhandledrejection: " + String(e.reason)] });
  });

  function invoke(name, ...args) {
    return new Promise((resolve) => {
      const id = ++seq;
      pending[id] = resolve;
      post({ id, method: name, args });
    });
  }

  window.__bridgeResolve = function (id, value) {
    const resolve = pending[id];
    if (resolve) {
      delete pending[id];
      resolve(value);
    }
  };
  window.__bridgeInvoke = invoke;

  window.Android = {
    // Synchronous getters are served from the snapshot injected at startup.
    getSettings: () => INIT.settings || null,
    getCoreInfo: () => INIT.coreInfo || null,
    listReceivedFiles: () => INIT.receivedFiles || "[]",
    devices: () => INIT.devices || "[]",

    // Fire-and-forget calls.
    setBars: () => {},
    toast: () => {},
    announce: () => post({ method: "announce" }),
    scan: () => post({ method: "scan" }),
    accept: (id) => post({ method: "accept", args: [id] }),
    decline: (id) => post({ method: "decline", args: [id] }),
    send: (target, filesJson, pin, text) => {
      const alias = "job-" + ++seq;
      post({ method: "send", args: [target, filesJson, pin, text, alias] });
      return alias;
    },
    cancelSend: (id) => post({ method: "cancelSend", args: [id] }),
    pickFiles: () => post({ method: "pickFiles" }),
    openFile: (p) => post({ method: "openFile", args: [p] }),
    shareFile: (p) => post({ method: "shareFile", args: [p] }),
    saveToDownloads: (p, n, m) => post({ method: "saveToDownloads", args: [p, n, m] }),
    copyText: (t) => post({ method: "copyText", args: [t] }),
    shareText: (t) => post({ method: "shareText", args: [t] }),
    openUrl: (u) => post({ method: "openUrl", args: [u] }),
    applySettings: (json) => post({ method: "applySettings", args: [json] }),
    stopShare: () => post({ method: "stopShare" }),
    receiveLink: (url, pin) => post({ method: "receiveLink", args: [url, pin] }),
    stopBrowserReceive: () => post({ method: "stopBrowserReceive" }),

    // Promise-based variants used by app.js through callAsync().
    readTextFileAsync: (p) => invoke("readTextFile", p),
    startShareAsync: (filesJson) => invoke("startShare", filesJson),
    shareStatusAsync: () => invoke("shareStatus"),
    startBrowserReceiveAsync: (pin, auto) => invoke("startBrowserReceive", pin, !!auto),
    updateBrowserReceiveAsync: (pin, auto) => invoke("updateBrowserReceive", pin, !!auto),
    browserReceiveStatusAsync: () => invoke("browserReceiveStatus"),
  };

  post({ method: "boot" });
})();
