use std::sync::Arc;
use std::time::{Duration, Instant};

use localsend_core::client::{self, LocalFile};
use localsend_core::state::{state, Config, DeviceInfo, KnownDevice};

fn main() {
    let mut cfg = Config::default();
    cfg.alias = "Sender Phone".into();
    cfg.port = 54000;
    cfg.fingerprint = "senderfp".into();
    cfg.save_dir = std::env::temp_dir().join("ls_sender").to_string_lossy().into_owned();

    localsend_core::tls::init(&cfg.save_dir, "");
    let st = state();
    st.set_config(cfg);
    let events: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ev2 = events.clone();
    *st.event_sink.lock().unwrap() = Some(Arc::new(move |line| {
        println!("EVENT {}", line);
        ev2.lock().unwrap().push(line);
    }));

    if let Ok(link) = std::env::var("LINK_URL") {
        let job = client::receive_link(st.clone(), link, std::env::var("SEND_PIN").ok());
        println!("JOB {}", job);
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            let done = events.lock().unwrap().iter().any(|e| {
                e.contains("\"type\":\"finished\"")
                    || e.contains("\"type\":\"error\"")
                    || e.contains("link-need-pin")
            });
            if done {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        return;
    }

    let target_ip = std::env::var("TARGET_IP").unwrap_or_else(|_| "127.0.0.1".into());
    let target_port: u16 = std::env::var("TARGET_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(53999);
    let target_fp = std::env::var("TARGET_FP").unwrap_or_else(|_| "testfp123".into());
    st.devices.lock().unwrap().insert(
        target_fp.clone(),
        KnownDevice {
            info: DeviceInfo {
                alias: "Test Phone".into(),
                version: "2.2".into(),
                device_model: Some("Test Device".into()),
                device_type: Some("mobile".into()),
                fingerprint: target_fp.clone(),
                port: target_port,
                protocol: std::env::var("TARGET_PROTOCOL").unwrap_or_else(|_| "http".into()),
                download: false,
                announce: None,
                pin: None,
            },
            ip: target_ip,
            last_seen: Instant::now(),
        },
    );

    let path = std::env::var("SEND_FILE").unwrap_or_else(|_| "/data/user/0/com.oc.ide/files/usr/tmp/sample.bin".into());
    let job = client::send(
        st.clone(),
        &target_fp,
        vec![LocalFile { path, name: "sent.bin".into(), mime: "application/octet-stream".into(), size: 0 }],
        std::env::var("SEND_PIN").ok(),
        None,
    );
    println!("JOB {}", job);

    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        let done = events.lock().unwrap().iter().any(|e| {
            e.contains("send-finished") || e.contains("send-declined") || e.contains("send-need-pin") || e.contains("\"type\":\"error\"")
        });
        if done {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
