use serde_json::json;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::http;
use crate::state::{AppState, DeviceInfo};
use crate::util::local_ipv4_addresses;

pub const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);
pub const DEFAULT_PORT: u16 = 53317;

fn announce_payload(state: &AppState, announce: bool) -> Vec<u8> {
    let info = state.self_info();
    json!({
        "alias": info.alias,
        "version": info.version,
        "deviceModel": info.device_model,
        "deviceType": info.device_type,
        "fingerprint": info.fingerprint,
        "port": info.port,
        "protocol": info.protocol,
        "download": info.download,
        "announce": announce,
    })
    .to_string()
    .into_bytes()
}

pub fn announce(state: &AppState) {
    let cfg = state.config();
    let payload = announce_payload(state, true);
    let ips = local_ipv4_addresses();
    let bind_ip = ips.first().copied().unwrap_or(Ipv4Addr::UNSPECIFIED);

    // Bind to the Wi-Fi address and pin multicast egress to that interface.
    // Without this, a phone with both Wi-Fi and cellular can send announcements
    // out of the cellular interface, so other devices never see it.
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    );
    if let Ok(socket) = socket {
        let _ = socket.set_reuse_address(true);
        if socket
            .bind(&std::net::SocketAddr::new(bind_ip.into(), 0).into())
            .is_err()
        {
            let _ = socket.bind(&std::net::SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), 0).into());
        }
        let _ = socket.set_broadcast(true);
        let _ = socket.set_multicast_ttl_v4(1);
        if !bind_ip.is_unspecified() {
            let _ = socket.set_multicast_if_v4(&bind_ip);
        }
        let sock: UdpSocket = socket.into();
        for _ in 0..2 {
            let _ = sock.send_to(&payload, (MULTICAST_ADDR, cfg.port));
            for ip in &ips {
                let _ = sock.send_to(&payload, (crate::util::subnet_broadcast(*ip), cfg.port));
            }
            thread::sleep(Duration::from_millis(40));
        }
    }
}

fn response_payload(info: &DeviceInfo, announce: bool) -> Vec<u8> {
    json!({
        "alias": info.alias,
        "version": info.version,
        "deviceModel": info.device_model,
        "deviceType": info.device_type,
        "fingerprint": info.fingerprint,
        "port": info.port,
        "protocol": info.protocol,
        "download": info.download,
        "announce": announce,
    })
    .to_string()
    .into_bytes()
}

pub fn start(state: Arc<AppState>) {
    let cfg = state.config();
    let port = cfg.port;

    // UDP multicast listener (also receives unicast register fallback responses).
    let listener_state = state.clone();
    thread::spawn(move || {
        let sock = match UdpSocket::bind(("0.0.0.0", port)) {
            Ok(s) => Arc::new(s),
            Err(e) => {
                listener_state.emit(json!({"type":"error","message":format!("Discovery socket failed: {}", e)}));
                return;
            }
        };
        let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = sock.join_multicast_v4(&MULTICAST_ADDR, &Ipv4Addr::UNSPECIFIED);
        for ip in local_ipv4_addresses() {
            let _ = sock.join_multicast_v4(&MULTICAST_ADDR, &ip);
        }
        let _ = sock.set_multicast_loop_v4(true);
        let mut buf = [0u8; 64 * 1024];
        loop {
            match sock.recv_from(&mut buf) {
                Ok((n, addr)) => {
                    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&buf[..n]) {
                        handle_announcement(&listener_state, &value, addr, &sock);
                    }
                }
                Err(_) => {
                    if !listener_state.running.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                }
            }
        }
    });

    // Periodic announcement + device pruning (every 10 s; prune every minute).
    let tick_state = state.clone();
    thread::spawn(move || {
        let mut ticks = 0u32;
        while tick_state.running.load(std::sync::atomic::Ordering::SeqCst) {
            announce(&tick_state);
            for _ in 0..2 {
                if !tick_state.running.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                thread::sleep(Duration::from_secs(5));
            }
            ticks += 1;
            if ticks % 6 == 0 {
                tick_state.prune_devices();
            }
        }
    });
}

fn handle_announcement(state: &Arc<AppState>, value: &serde_json::Value, addr: SocketAddr, sock: &Arc<UdpSocket>) {
    let mut info: DeviceInfo = match serde_json::from_value(value.clone()) {
        Ok(i) => i,
        Err(_) => return,
    };
    if info.fingerprint.is_empty() || info.fingerprint == state.self_info().fingerprint {
        return;
    }
    let announce = info.announce.unwrap_or(false);
    if announce {
        let ip = addr.ip().to_string();
        // Respond with a register request (two-way discovery), as the protocol prefers.
        let s = state.clone();
        let fallback_info = state.self_info();
        let peer_addr = addr;
        let sock = sock.clone();
        thread::spawn(move || {
            let port = if info.port == 0 { DEFAULT_PORT } else { info.port };
            info.port = port;
            let me = s.self_info();
            let reg = json!({
                "alias": me.alias,
                "version": me.version,
                "deviceModel": me.device_model,
                "deviceType": me.device_type,
                "fingerprint": me.fingerprint,
                "port": me.port,
                "protocol": me.protocol,
                "download": me.download,
            });
            let announced_tls = info.protocol.eq_ignore_ascii_case("https");
            let mut ok = false;
            for tls in [announced_tls, !announced_tls] {
                if let Some(resp) = http::post_json(&ip, port, tls, "/api/localsend/v2/register", &reg, Duration::from_millis(1500)) {
                    if resp.status == 200 {
                        if let Ok(mut peer) = serde_json::from_slice::<DeviceInfo>(&resp.body) {
                            if peer.port == 0 {
                                peer.port = port;
                            }
                            if peer.protocol.is_empty() {
                                peer.protocol = if tls { "https".into() } else { "http".into() };
                            }
                            s.upsert_device(peer, ip.clone());
                        } else {
                            s.upsert_device(info.clone(), ip.clone());
                        }
                        ok = true;
                        break;
                    }
                }
            }
            if !ok {
                // UDP fallback: reply with our own announcement (announce = false).
                let payload = response_payload(&fallback_info, false);
                let _ = sock.send_to(&payload, peer_addr);
            }
        });
    } else {
        state.upsert_device(info, addr.ip().to_string());
    }
}

/// Legacy HTTP discovery: probe every host in our /24 with POST /register.
pub fn scan_lan(state: Arc<AppState>) {
    thread::spawn(move || {
        let cfg = state.config();
        let me = state.self_info();
        let reg = json!({
            "alias": me.alias,
            "version": me.version,
            "deviceModel": me.device_model,
            "deviceType": me.device_type,
            "fingerprint": me.fingerprint,
            "port": me.port,
            "protocol": me.protocol,
            "download": me.download,
        });
        let ips = local_ipv4_addresses();
        let mut prefixes = Vec::new();
        for ip in &ips {
            let p = crate::util::subnet_prefix(*ip);
            if !prefixes.contains(&p) {
                prefixes.push(p);
            }
        }
        for (a, b, c) in prefixes {
            let mut handles = Vec::new();
            for host in 1u16..=254 {
                let ip = Ipv4Addr::new(a, b, c, host as u8);
                if ips.contains(&ip) {
                    continue;
                }
                let reg = reg.clone();
                let port = cfg.port;
                handles.push(thread::spawn(move || {
                    for tls in [true, false] {
                        if let Some(resp) = http::post_json(
                            &ip.to_string(),
                            port,
                            tls,
                            "/api/localsend/v2/register",
                            &reg,
                            Duration::from_millis(300),
                        ) {
                            if resp.status == 200 {
                                if let Ok(mut info) = serde_json::from_slice::<DeviceInfo>(&resp.body) {
                                    if info.port == 0 {
                                        info.port = port;
                                    }
                                    if info.protocol.is_empty() {
                                        info.protocol = if tls { "https".into() } else { "http".into() };
                                    }
                                    return Some((info, ip.to_string()));
                                }
                            }
                        }
                    }
                    None
                }));
                if handles.len() >= 32 {
                    for h in handles.drain(..) {
                        if let Ok(Some((info, ip))) = h.join() {
                            state.upsert_device(info, ip);
                        }
                    }
                }
            }
            for h in handles.drain(..) {
                if let Ok(Some((info, ip))) = h.join() {
                    state.upsert_device(info, ip);
                }
            }
        }
    });
}
