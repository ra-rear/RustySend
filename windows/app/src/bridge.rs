//! Windows bridge for the LocalSend core + web UI.
//!
//! This replaces the Android Java shell: it exposes the same `window.Android`
//! surface to the web UI, persists settings, and translates calls into the
//! platform-neutral Rust core.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use localsend_core::state::{state, Config, SharedFile};
use localsend_core::{api, client, discovery, start_core, util};

/// Events sent from worker threads to the webview main loop.
pub enum UserEvent {
    Eval(String),
}

/// Evaluates JavaScript inside the webview (thread-safe).
pub type Eval = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub alias: String,
    pub port: u16,
    pub pin_enabled: bool,
    pub pin: String,
    pub quick_save: bool,
    pub encryption: bool,
    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            alias: hostname(),
            port: 53317,
            pin_enabled: false,
            pin: String::new(),
            quick_save: false,
            encryption: true,
            theme: "system".into(),
        }
    }
}

pub fn hostname() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into())
}

fn home_dir() -> PathBuf {
    std::env::var("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("C:\\"))
}

pub fn app_data_dir() -> PathBuf {
    std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("RustySend")
}

pub fn default_save_dir() -> PathBuf {
    home_dir().join("Downloads").join("RustySend")
}

fn downloads_dir() -> PathBuf {
    home_dir().join("Downloads")
}

pub fn local_ip() -> String {
    util::local_ipv4_addresses()
        .first()
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "127.0.0.1".into())
}

fn port_available(port: u16) -> bool {
    let tcp = std::net::TcpListener::bind(("0.0.0.0", port)).is_ok();
    let udp = std::net::UdpSocket::bind(("0.0.0.0", port)).is_ok();
    tcp && udp
}

fn find_free_port() -> Option<u16> {
    let tcp = std::net::TcpListener::bind(("0.0.0.0", 0)).ok()?;
    let port = tcp.local_addr().ok()?.port();
    drop(tcp);
    std::net::UdpSocket::bind(("0.0.0.0", port)).ok()?;
    Some(port)
}

fn load_settings(data_dir: &PathBuf) -> Settings {
    std::fs::read_to_string(data_dir.join("settings.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_settings(data_dir: &PathBuf, settings: &Settings) {
    if let Ok(raw) = serde_json::to_string_pretty(settings) {
        let _ = std::fs::write(data_dir.join("settings.json"), raw);
    }
}

fn load_or_create_fingerprint(data_dir: &PathBuf) -> String {    let path = data_dir.join("http-fingerprint.txt");
    if let Ok(fp) = std::fs::read_to_string(&path) {
        let fp = fp.trim().to_string();
        if !fp.is_empty() {
            return fp;
        }
    }
    let fp = util::random_hex(16);
    let _ = std::fs::write(&path, &fp);
    fp
}

pub struct Bridge {
    pub settings: Mutex<Settings>,
    pub jobs: Mutex<HashMap<String, String>>,
    pub running_port: Mutex<u16>,
    pub data_dir: PathBuf,
    pub save_dir: PathBuf,
    pub fingerprint: String,
}

impl Bridge {
    pub fn new() -> Arc<Self> {
        let data_dir = app_data_dir();
        let _ = std::fs::create_dir_all(&data_dir);
        let save_dir = default_save_dir();
        let _ = std::fs::create_dir_all(&save_dir);
        let settings = load_settings(&data_dir);
        if !data_dir.join("settings.json").exists() {
            save_settings(&data_dir, &settings);
        }
        let fingerprint = load_or_create_fingerprint(&data_dir);
        Arc::new(Self {
            settings: Mutex::new(settings),
            jobs: Mutex::new(HashMap::new()),
            running_port: Mutex::new(53317),
            data_dir,
            save_dir,
            fingerprint,
        })
    }

    pub fn start(&self) {
        // Port 53317 is the LocalSend default, but another LocalSend app may
        // already be running on this machine. Fall back to a free port; the
        // actual port is advertised during discovery, so interop still works.
        let mut s = self.settings.lock().unwrap().clone();
        if !port_available(s.port) {
            if let Some(free) = find_free_port() {
                eprintln!("[app] port {} busy, using {}", s.port, free);
                s.port = free;
                *self.settings.lock().unwrap() = s.clone();
                save_settings(&self.data_dir, &s);
            }
        }
        *self.running_port.lock().unwrap() = s.port;
        start_core(self.core_config());
    }

    pub fn core_config(&self) -> Config {
        let s = self.settings.lock().unwrap().clone();
        Config {
            alias: s.alias,
            port: s.port,
            fingerprint: self.fingerprint.clone(),
            device_model: hostname(),
            device_type: "desktop".into(),
            pin: if s.pin_enabled { s.pin } else { String::new() },
            save_dir: self.save_dir.to_string_lossy().into_owned(),
            quick_save: s.quick_save,
            encryption: s.encryption,
            data_dir: self.data_dir.to_string_lossy().into_owned(),
        }
    }

    pub fn settings_json(&self) -> String {
        let s = self.settings.lock().unwrap().clone();
        let info = state().self_info();
        json!({
            "alias": s.alias,
            "port": s.port,
            "pinEnabled": s.pin_enabled,
            "pin": s.pin,
            "quickSave": s.quick_save,
            "encryption": s.encryption,
            "theme": s.theme,
            "version": "1.0.0",
            "deviceModel": hostname(),
            "saveDir": self.save_dir.to_string_lossy(),
            "ip": local_ip(),
            "fingerprint": info.fingerprint,
        })
        .to_string()
    }

    pub fn core_info_json(&self) -> String {
        let info = state().self_info();
        json!({
            "fingerprint": info.fingerprint,
            "protocol": info.protocol,
            "ip": local_ip(),
            "port": info.port,
            "version": info.version,
            "alias": info.alias,
            "saveDir": self.save_dir.to_string_lossy(),
        })
        .to_string()
    }

    pub fn devices_json(&self) -> String {
        let devices: Vec<Value> = state()
            .devices
            .lock()
            .unwrap()
            .values()
            .map(|d| {
                json!({
                    "alias": d.info.alias,
                    "fingerprint": d.info.fingerprint,
                    "deviceModel": d.info.device_model,
                    "deviceType": d.info.device_type,
                    "ip": d.ip,
                    "port": d.info.port,
                    "protocol": d.info.protocol,
                })
            })
            .collect();
        json!(devices).to_string()
    }

    /// Lists files that were received into the save directory, newest first.
    pub fn received_files_json(&self) -> String {
        let dir = self.save_dir.clone();
        let mut items: Vec<Value> = Vec::new();
        let mut names: Vec<(u64, PathBuf)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    let modified = entry
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    names.push((modified, path));
                }
            }
        }
        names.sort_by(|a, b| b.0.cmp(&a.0));
        for (modified, path) in names.into_iter().take(300) {
            let meta = std::fs::metadata(&path).ok();
            items.push(json!({
                "path": path.to_string_lossy(),
                "fileName": path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                "fileType": mime_guess::from_path(&path).first_or_octet_stream().to_string(),
                "size": meta.map(|m| m.len()).unwrap_or(0),
                "time": modified,
            }));
        }
        json!(items).to_string()
    }

    fn apply_settings(&self, raw: &str) {
        let Ok(mut next) = serde_json::from_str::<Settings>(raw) else {
            return;
        };
        if next.port < 1024 {
            next.port = 53317;
        }
        *self.settings.lock().unwrap() = next.clone();
        save_settings(&self.data_dir, &next);
        // The HTTP server keeps its startup port until the app is restarted.
        let mut cfg = self.core_config();
        let running = *self.running_port.lock().unwrap();
        if cfg.port != running {
            cfg.port = running;
        }
        state().set_config(cfg);
    }

    /// Handles one IPC message from the UI.
    pub fn handle_ipc(&self, msg: &str, eval: Eval) {
        let v: Value = serde_json::from_str(msg).unwrap_or_default();
        let method = v["method"].as_str().unwrap_or_default();
        let args = v["args"].as_array().cloned().unwrap_or_default();
        let id = v["id"].as_u64();

        let reply = |val: String| {
            if let Some(id) = id {
                let quoted = serde_json::to_string(&val).unwrap_or_else(|_| "\"\"".into());
                eval(format!(
                    "window.__bridgeResolve && window.__bridgeResolve({}, {})",
                    id, quoted
                ));
            }
        };

        let arg_str = |i: usize| -> String {
            args.get(i)
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .to_string()
        };
        let arg_bool = |i: usize| args.get(i).and_then(|x| x.as_bool()).unwrap_or(false);

        match method {
            "announce" => discovery::announce(&state()),
            "scan" => discovery::scan_lan(state()),
            "accept" => api::accept_session(&state(), &arg_str(0)),
            "decline" => api::decline_session(&state(), &arg_str(0)),
            "send" => {
                let files: Vec<client::LocalFile> =
                    serde_json::from_str(&arg_str(1)).unwrap_or_default();
                let pin = arg_str(2);
                let text = arg_str(3);
                let alias = arg_str(4);
                let real = client::send(
                    state(),
                    &arg_str(0),
                    files,
                    if pin.is_empty() { None } else { Some(pin) },
                    if text.is_empty() { None } else { Some(text) },
                );
                if !alias.is_empty() {
                    self.jobs.lock().unwrap().insert(alias, real);
                }
            }
            "cancelSend" => {
                let alias = arg_str(0);
                let real = self
                    .jobs
                    .lock()
                    .unwrap()
                    .get(&alias)
                    .cloned()
                    .unwrap_or(alias);
                client::cancel_send(&state(), &real);
            }
            "applySettings" => self.apply_settings(&arg_str(0)),
            "getSettings" => reply(self.settings_json()),
            "getCoreInfo" => reply(self.core_info_json()),
            "listReceivedFiles" => reply(self.received_files_json()),
            "devices" => reply(self.devices_json()),
            "readTextFile" => {
                let path = arg_str(0);
                let text = std::fs::read(&path)
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .unwrap_or_default();
                reply(text);
            }
            "pickFiles" => {
                let eval = eval.clone();
                std::thread::spawn(move || {
                    let picked = rfd::FileDialog::new().pick_files().unwrap_or_default();
                    let items: Vec<Value> = picked
                        .iter()
                        .map(|p| {
                            json!({
                                "path": p.to_string_lossy(),
                                "name": p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into()),
                                "size": std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                                "mime": mime_guess::from_path(p).first_or_octet_stream().to_string(),
                            })
                        })
                        .collect();
                    let js = format!(
                        "window.onFilesPicked && window.onFilesPicked({})",
                        serde_json::to_string(&items).unwrap_or_else(|_| "[]".into())
                    );
                    eval(js);
                });
            }
            "openFile" => {
                let path = arg_str(0);
                if open::that(&path).is_err() {
                    let _ = std::process::Command::new("explorer")
                        .arg(format!("/select,\"{}\"", path))
                        .spawn();
                }
            }
            "shareFile" => {
                let path = arg_str(0);
                let _ = std::process::Command::new("explorer")
                    .arg(format!("/select,\"{}\"", path))
                    .spawn();
            }
            "saveToDownloads" => {
                let path = PathBuf::from(arg_str(0));
                let name = arg_str(1);
                let name = if name.is_empty() {
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "file".into())
                } else {
                    name
                };
                let dest_dir = downloads_dir();
                let _ = std::fs::create_dir_all(&dest_dir);
                let dest = util::unique_path(&dest_dir, &name);
                let _ = std::fs::copy(&path, &dest);
            }
            "openUrl" => {
                let _ = open::that_detached(arg_str(0));
            }
            "copyText" => {
                let _ = clipboard_win::set_clipboard_string(&arg_str(0));
            }
            "shareText" => {
                let _ = clipboard_win::set_clipboard_string(&arg_str(0));
            }
            "startShare" => {
                let files: Vec<Value> = serde_json::from_str(&arg_str(0)).unwrap_or_default();
                let shared: Vec<SharedFile> = files
                    .iter()
                    .filter_map(|f| {
                        let path = f.get("path")?.as_str()?.to_string();
                        let file_name = f
                            .get("name")
                            .and_then(|x| x.as_str())
                            .map(|s| s.to_string())
                            .filter(|s| !s.is_empty())
                            .or_else(|| {
                                std::path::Path::new(&path)
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                            })
                            .unwrap_or_else(|| "file".into());
                        let file_type = f
                            .get("mime")
                            .and_then(|x| x.as_str())
                            .map(|s| s.to_string())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| {
                                mime_guess::from_path(&path)
                                    .first_or_octet_stream()
                                    .to_string()
                            });
                        let size = f
                            .get("size")
                            .and_then(|x| x.as_u64())
                            .filter(|n| *n > 0)
                            .unwrap_or_else(|| {
                                std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0)
                            });
                        Some(SharedFile {
                            id: util::random_hex(6),
                            path,
                            file_name,
                            file_type,
                            size,
                        })
                    })
                    .collect();
                let pin = state().config().pin;
                reply(api::start_share(&state(), shared, pin).to_string());
            }
            "stopShare" => api::stop_share(&state()),
            "shareStatus" => reply(api::share_status(&state()).to_string()),
            "receiveLink" => {
                let pin = arg_str(1);
                client::receive_link(
                    state(),
                    arg_str(0),
                    if pin.is_empty() { None } else { Some(pin) },
                );
            }
            "startBrowserReceive" => {
                let res = api::start_browser_receive(&state(), arg_str(0), arg_bool(1));
                reply(res.to_string());
            }
            "updateBrowserReceive" => {
                let res = api::update_browser_receive(&state(), arg_str(0), arg_bool(1));
                reply(res.to_string());
            }
            "stopBrowserReceive" => api::stop_browser_receive(&state()),
            "browserReceiveStatus" => reply(api::browser_receive_status(&state()).to_string()),
            "toast" | "setBars" => {}
            "boot" => eprintln!("[bridge] ui booted"),
            "jsError" => {
                let parts: Vec<String> = args
                    .iter()
                    .map(|a| a.as_str().map(|s| s.to_string()).unwrap_or_else(|| a.to_string()))
                    .collect();
                eprintln!("[ui-error] {}", parts.join(" | "));
            }
            other => eprintln!("[bridge] unknown method: {other}"),
        }
    }
}
