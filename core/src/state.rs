use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::util::random_hex;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    #[serde(default = "default_alias")]
    pub alias: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub device_model: String,
    #[serde(default = "default_device_type")]
    pub device_type: String,
    #[serde(default)]
    pub pin: String,
    #[serde(default)]
    pub save_dir: String,
    #[serde(default)]
    pub quick_save: bool,
    #[serde(default = "default_true")]
    pub encryption: bool,
    #[serde(default)]
    pub data_dir: String,
}

fn default_true() -> bool {
    true
}

fn default_alias() -> String {
    "LocalSend Lite".into()
}
fn default_port() -> u16 {
    53317
}
fn default_device_type() -> String {
    "mobile".into()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            alias: default_alias(),
            port: default_port(),
            fingerprint: random_hex(8),
            device_model: String::new(),
            device_type: default_device_type(),
            pin: String::new(),
            save_dir: std::env::temp_dir().to_string_lossy().into_owned(),
            quick_save: false,
            encryption: true,
            data_dir: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct DeviceInfo {
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub version: String,
    #[serde(default, rename = "deviceModel")]
    pub device_model: Option<String>,
    #[serde(default, rename = "deviceType")]
    pub device_type: Option<String>,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub download: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announce: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
}

#[derive(Clone, Debug)]
pub struct KnownDevice {
    pub info: DeviceInfo,
    pub ip: String,
    pub last_seen: Instant,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileMeta {
    pub id: String,
    #[serde(rename = "fileName")]
    pub file_name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default, rename = "fileType")]
    pub file_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    Pending,
    Accepted,
    Declined,
    Cancelled,
}

pub struct Session {
    pub id: String,
    pub sender: DeviceInfo,
    pub sender_ip: IpAddr,
    pub files: HashMap<String, FileMeta>,
    pub file_order: Vec<String>,
    pub tokens: HashMap<String, String>,
    pub decision: Decision,
    pub received: HashSet<String>,
    pub saved: Vec<Value>,
    pub total_size: u64,
    pub received_size: u64,
    pub last_progress_emit: Instant,
}

#[derive(Clone, Debug)]
pub struct SharedFile {
    pub id: String,
    pub path: String,
    pub file_name: String,
    pub file_type: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct ShareSession {
    pub id: String,
    pub files: Vec<SharedFile>,
    pub pin: String,
    pub created: Instant,
}

#[derive(Clone, Debug)]
pub struct BrowserReceive {
    pub pin: String,
    pub auto_accept: bool,
    pub created: Instant,
}

pub struct Pending {
    pub decision: Decision,
    pub session: Option<Session>,
    pub last_activity: Instant,
}

pub struct SendJob {
    pub cancelled: AtomicBool,
}

pub struct AppState {
    pub config: Mutex<Config>,
    pub devices: Mutex<HashMap<String, KnownDevice>>,
    pub sessions: Mutex<HashMap<String, Arc<(Mutex<Pending>, Condvar)>>>,
    pub send_jobs: Mutex<HashMap<String, Arc<SendJob>>>,
    pub event_sink: Mutex<Option<Arc<dyn Fn(String) + Send + Sync>>>,
    pub running: AtomicBool,
    pub server_port: AtomicU64,
    pub self_fingerprint: Mutex<String>,
    pub share: Mutex<Option<ShareSession>>,
    pub browser_receive: Mutex<Option<BrowserReceive>>,
}

pub static STATE: OnceLock<Arc<AppState>> = OnceLock::new();

pub fn state() -> Arc<AppState> {
    STATE.get_or_init(|| {
        Arc::new(AppState {
            config: Mutex::new(Config::default()),
            devices: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            send_jobs: Mutex::new(HashMap::new()),
            event_sink: Mutex::new(None),
            running: AtomicBool::new(false),
            server_port: AtomicU64::new(0),
            self_fingerprint: Mutex::new(String::new()),
            share: Mutex::new(None),
            browser_receive: Mutex::new(None),
        })
    })
    .clone()
}

impl AppState {
    pub fn emit(&self, event: Value) {
        let line = event.to_string();
        let sink = self.event_sink.lock().unwrap().clone();
        if let Some(f) = sink {
            f(line.clone());
        }
        if std::env::var("LS_DEBUG_EVENTS").is_ok() {
            eprintln!("[event] {}", line);
        }
    }

    pub fn config(&self) -> Config {
        self.config.lock().unwrap().clone()
    }

    pub fn set_config(&self, cfg: Config) {
        *self.config.lock().unwrap() = cfg;
    }

    pub fn self_info(&self) -> DeviceInfo {
        let cfg = self.config();
        let fingerprint = if cfg.encryption {
            crate::tls::context()
                .map(|c| c.fingerprint.clone())
                .unwrap_or_else(|| cfg.fingerprint.clone())
        } else {
            cfg.fingerprint
        };
        let download = self.share.lock().map(|s| s.is_some()).unwrap_or(false);
        DeviceInfo {
            alias: cfg.alias,
            version: "2.2".into(),
            device_model: if cfg.device_model.is_empty() { None } else { Some(cfg.device_model) },
            device_type: Some(cfg.device_type),
            fingerprint,
            port: cfg.port,
            protocol: if cfg.encryption { "https".into() } else { "http".into() },
            download,
            announce: None,
            pin: None,
        }
    }

    pub fn upsert_device(&self, info: DeviceInfo, ip: String) -> bool {
        if info.fingerprint.is_empty() || info.fingerprint == self.self_info().fingerprint {
            return false;
        }
        let alias = if info.alias.is_empty() {
            "Unknown".to_string()
        } else {
            info.alias.clone()
        };
        let mut dev = KnownDevice {
            info: DeviceInfo { alias, port: if info.port == 0 { 53317 } else { info.port }, ..info },
            ip,
            last_seen: Instant::now(),
        };
        if dev.info.protocol.is_empty() {
            dev.info.protocol = "http".into();
        }
        let mut devices = self.devices.lock().unwrap();
        let key = dev.info.fingerprint.clone();
        let is_new = !devices.contains_key(&key);
        let changed = is_new
            || devices
                .get(&key)
                .map(|d| d.info.alias != dev.info.alias || d.ip != dev.ip || d.info.port != dev.info.port)
                .unwrap_or(true);
        devices.insert(key, dev);
        drop(devices);
        if changed {
            self.emit_devices();
        }
        changed
    }

    pub fn emit_devices(&self) {
        let devices: Vec<Value> = {
            let map = self.devices.lock().unwrap();
            map.values()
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
                .collect()
        };
        self.emit(json!({"type": "devices", "devices": devices}));
    }

    pub fn prune_devices(&self) {
        let mut devices = self.devices.lock().unwrap();
        let before = devices.len();
        devices.retain(|_, d| d.last_seen.elapsed() < Duration::from_secs(180));
        let changed = devices.len() != before;
        drop(devices);
        if changed {
            self.emit_devices();
        }
    }
}
