use std::net::{Ipv4Addr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use localsend_core::state::{state, Config};

fn main() {
    let ips = localsend_core::util::local_ipv4_addresses();
    println!("local ips: {:?}", ips);

    let sock = match UdpSocket::bind(("0.0.0.0", 53317)) {
        Ok(s) => {
            println!("bind 53317: OK");
            Some(s)
        }
        Err(e) => {
            println!("bind 53317 failed: {} (is the LocalSend app running?)", e);
            None
        }
    };
    if let Some(sock) = &sock {
        let group = Ipv4Addr::new(224, 0, 0, 167);
        println!("join default: {:?}", sock.join_multicast_v4(&group, &Ipv4Addr::UNSPECIFIED));
        for ip in &ips {
            println!("join {}: {:?}", ip, sock.join_multicast_v4(&group, ip));
        }
        sock.set_read_timeout(Some(Duration::from_millis(400))).ok();

        // Announce from the Wi-Fi address (the app does the same). Use port 53318 so any
        // UDP fallback reply lands on a socket we control.
        let target: Ipv4Addr = std::env::var("TARGET_IP")
            .unwrap_or_else(|_| "10.44.136.112".into())
            .parse()
            .unwrap_or(Ipv4Addr::new(10, 44, 136, 112));
        let sender = UdpSocket::bind((ips[0], 53318))
            .or_else(|_| UdpSocket::bind(("0.0.0.0", 53318)));
        if let Ok(sender) = sender {
            sender.set_broadcast(true).ok();
            sender.set_read_timeout(Some(Duration::from_millis(300))).ok();
            let payload = br#"{"alias":"Diag Phone","version":"2.2","deviceModel":"diag","deviceType":"mobile","fingerprint":"diagfp","port":53318,"protocol":"http","download":false,"announce":true}"#;
            for _ in 0..3 {
                let _ = sender.send_to(payload, (group, 53317));
                let _ = sender.send_to(payload, (localsend_core::util::subnet_broadcast(ips[0]), 53317));
                let _ = sender.send_to(payload, (target, 53317));
                std::thread::sleep(Duration::from_millis(80));
            }
            // Drain any replies to the announcement socket for a few seconds.
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(6) {
                let mut buf = [0u8; 65536];
                if let Ok((n, from)) = sender.recv_from(&mut buf) {
                    println!("REPLY {} from {}: {}", n, from, String::from_utf8_lossy(&buf[..n.min(400)]));
                }
            }
        }
    }

    // Scan the subnet in parallel, printing discovered devices.
    let st = state();
    let mut cfg = Config::default();
    cfg.alias = "Diag Phone".into();
    cfg.port = 53317;
    cfg.fingerprint = "diagfp".into();
    cfg.encryption = false;
    cfg.save_dir = std::env::temp_dir().join("ls_diag").to_string_lossy().into_owned();
    st.set_config(cfg);
    *st.event_sink.lock().unwrap() = Some(Arc::new(|line| println!("EVENT {}", line)));
    localsend_core::discovery::scan_lan(st.clone());

    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        if let Some(sock) = &sock {
            let mut buf = [0u8; 65536];
            match sock.recv_from(&mut buf) {
                Ok((n, from)) => println!("RX {} from {}: {}", n, from, String::from_utf8_lossy(&buf[..n.min(300)])),
                Err(_) => {}
            }
        } else {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    println!("diag done");
}
