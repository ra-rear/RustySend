use std::sync::Arc;
use std::time::Duration;

use localsend_core::state::{state, Config};

fn main() {
    let mut cfg = Config::default();
    cfg.alias = std::env::var("LS_ALIAS").unwrap_or_else(|_| "Test Phone".into());
    cfg.port = std::env::var("LS_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(53999);
    cfg.fingerprint = std::env::var("LS_FP").unwrap_or_else(|_| "testfp123".into());
    cfg.device_model = "Test Device".into();
    cfg.device_type = "mobile".into();
    cfg.save_dir = std::env::var("LS_SAVE").unwrap_or_else(|_| {
        std::env::temp_dir().join("ls_received").to_string_lossy().into_owned()
    });
    cfg.pin = std::env::var("LS_PIN").unwrap_or_default();
    cfg.encryption = std::env::var("LS_ENCRYPTION").map(|v| v != "0" && v != "false").unwrap_or(false);

    let st = state();
    *st.event_sink.lock().unwrap() = Some(Arc::new(|line| println!("EVENT {}", line)));
    localsend_core::start_core(cfg);
    println!("LocalSend core listening (http) on port {}", st.config().port);
    if let Ok(file) = std::env::var("LS_SHARE_FILE") {
        let name = std::path::Path::new(&file)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());
        let shared = vec![localsend_core::state::SharedFile {
            id: "share1".into(),
            path: file,
            file_name: name,
            file_type: "application/octet-stream".into(),
            size: 0,
        }];
        let pin = st.config().pin.clone();
        let status = localsend_core::api::start_share(&st, shared, pin);
        println!("SHARE {}", status);
    }
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}
