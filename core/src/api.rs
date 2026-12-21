use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Write};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::discovery;
use crate::http::{self, BodyReader, ReadWrite, RequestHead, MAX_JSON_BODY};
use crate::state::{
    AppState, BrowserReceive, Decision, DeviceInfo, FileMeta, Pending, Session, ShareSession,
    SharedFile,
};
use crate::tls;
use crate::util::{human_size, random_hex, sanitize_filename, unique_path};

const API: &str = "/api/localsend/v2";

enum Resp {
    Empty(u16),
    Json(u16, Value),
    Html(u16, String),
    File { path: PathBuf, mime: String, name: String },
}

fn write_resp(stream: &mut dyn ReadWrite, resp: Resp) {
    match resp {
        Resp::Empty(status) => http::write_empty(stream, status),
        Resp::Json(status, value) => http::write_json(stream, status, &value),
        Resp::Html(status, body) => {
            let _ = http::write_response(stream, status, "text/html; charset=utf-8", body.as_bytes());
        }
        Resp::File { path, mime, name } => {
            let meta = match std::fs::metadata(&path) {
                Ok(m) => m,
                Err(_) => {
                    http::write_empty(stream, 404);
                    return;
                }
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=\"{}\"\r\nConnection: close\r\n\r\n",
                mime,
                meta.len(),
                name.replace('"', "_")
            );
            if stream.write_all(head.as_bytes()).is_err() {
                return;
            }
            if let Ok(mut file) = File::open(&path) {
                let mut writer = stream;
                let _ = std::io::copy(&mut file, &mut writer);
            }
        }
    }
}

pub fn start_server(state: Arc<AppState>) {
    let cfg = state.config();
    let server_state = state.clone();
    thread::spawn(move || {
        let listener = match TcpListener::bind(("0.0.0.0", cfg.port)) {
            Ok(l) => l,
            Err(e) => {
                server_state.emit(json!({"type":"error","message":format!("Server failed on port {}: {}", cfg.port, e)}));
                return;
            }
        };
        for stream in listener.incoming() {
            if !server_state.running.load(Ordering::SeqCst) {
                break;
            }
            if let Ok(stream) = stream {
                let s = server_state.clone();
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(120)));
                    let _ = stream.set_nodelay(true);
                    let peer = stream.peer_addr().ok();
                    if s.config().encryption {
                        match tls::wrap_server(stream) {
                            Ok(mut tls_stream) => {
                                let _ = handle_connection(&mut *tls_stream, &s, peer);
                            }
                            Err(_) => {}
                        }
                    } else {
                        let mut plain = stream;
                        let _ = handle_connection(&mut plain, &s, peer);
                    }
                });
            }
        }
    });

    // Session janitor.
    let janitor = state.clone();
    thread::spawn(move || {
        while janitor.running.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_secs(20));
            let mut sessions = janitor.sessions.lock().unwrap();
            sessions.retain(|_, pair| {
                let pend = pair.0.lock().unwrap();
                let idle = pend.last_activity.elapsed();
                match pend.decision {
                    Decision::Accepted => idle < Duration::from_secs(300),
                    _ => idle < Duration::from_secs(180),
                }
            });
        }
    });
}

fn handle_connection(
    stream: &mut dyn ReadWrite,
    state: &Arc<AppState>,
    peer: Option<SocketAddr>,
) -> std::io::Result<()> {
    let peer_ip = peer.map(|p| p.ip());
    let mut reader = BufReader::new(&mut *stream);
    let head = match http::read_head(&mut reader) {
        Ok(h) => h,
        Err(_) => return Ok(()),
    };
    let route = head.path.clone();
    let mut resp = Resp::Empty(404);

    if head.method == "GET" && route == "/" {
        let cfg = state.config();
        let name = html_escape(&cfg.alias);
        let peer_txt = peer.map(|p| p.ip().to_string()).unwrap_or_else(|| "unknown".to_string());
        let body = format!(
            "<!doctype html><html><head><meta name=viewport content='width=device-width,initial-scale=1'><title>{}</title></head>\
             <body style='font-family:sans-serif;text-align:center;padding:3rem;background:#0d1f18;color:#e8f5ee'>\
             <h1>{}</h1><p>LocalSend Lite is running.</p>\
             <p style='font-size:1.3em'>Client address: <b>{}</b></p>\
             <p>Open the app to send or receive files.</p></body></html>",
            name, name, peer_txt
        );
        resp = Resp::Html(200, body);
    } else if head.method == "GET" && route == format!("{}/info", API) {
        resp = Resp::Json(200, serde_json::to_value(state.self_info()).unwrap());
    } else if head.method == "POST" && route == format!("{}/register", API) {
        match read_body(&mut reader, &head) {
            Ok(body) => {
                let info: DeviceInfo = serde_json::from_slice(&body).unwrap_or_default();
                let ip = peer_ip.map(|p| p.to_string()).unwrap_or_default();
                state.upsert_device(info, ip);
                resp = Resp::Json(200, serde_json::to_value(state.self_info()).unwrap());
            }
            Err(_) => resp = Resp::Empty(400),
        }
    } else if head.method == "POST" && route == format!("{}/prepare-upload", API) {
        match read_body(&mut reader, &head) {
            Ok(body) => resp = handle_prepare_upload(state, &head, &body, peer_ip),
            Err(_) => resp = Resp::Empty(400),
        }
    } else if head.method == "POST" && route == format!("{}/upload", API) {
        resp = Resp::Empty(handle_upload_body(&mut reader, &head, state, peer_ip));
    } else if head.method == "POST" && route == format!("{}/cancel", API) {
        let session_id = head.query.get("sessionId").cloned().unwrap_or_default();
        cancel_receive(state, &session_id);
        resp = Resp::Empty(200);
    } else if head.method == "POST" && route == format!("{}/prepare-download", API) {
        resp = handle_prepare_download(state, &head);
    } else if head.method == "GET" && route == format!("{}/download", API) {
        resp = handle_download(state, &head);
    }

    drop(reader);
    write_resp(stream, resp);
    Ok(())
}

fn read_body<R: std::io::BufRead>(reader: &mut R, head: &RequestHead) -> std::io::Result<Vec<u8>> {
    BodyReader::new(head, reader).read_all(MAX_JSON_BODY)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Renders text as a compact SVG QR code (for link sharing).
fn qr_svg(text: &str) -> String {
    let qr = match qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium) {
        Ok(q) => q,
        Err(_) => return String::new(),
    };
    let size = qr.size();
    let dim = size + 2;
    let mut path = String::new();
    for y in 0..size {
        for x in 0..size {
            if qr.get_module(x, y) {
                path.push_str(&format!("M{},{}h1v1h-1z", x + 1, y + 1));
            }
        }
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {dim} {dim}\" shape-rendering=\"crispEdges\" role=\"img\" aria-label=\"QR code\">\
         <rect width=\"{dim}\" height=\"{dim}\" fill=\"#ffffff\"/>\
         <path fill=\"#000000\" d=\"{path}\"/></svg>",
        dim = dim,
        path = path
    )
}

fn handle_prepare_upload(
    state: &Arc<AppState>,
    head: &RequestHead,
    body: &[u8],
    peer_ip: Option<IpAddr>,
) -> Resp {
    let value: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return Resp::Empty(400),
    };

    let cfg = state.config();
    if !cfg.pin.is_empty() {
        let provided = head.query.get("pin").cloned().unwrap_or_default();
        if provided != cfg.pin {
            return Resp::Empty(401);
        }
    }

    // Only one active session at a time.
    {
        let sessions = state.sessions.lock().unwrap();
        if !sessions.is_empty() {
            return Resp::Empty(409);
        }
    }

    let sender: DeviceInfo = value
        .get("info")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();

    let mut files: HashMap<String, FileMeta> = HashMap::new();
    let mut file_order = Vec::new();
    if let Some(map) = value.get("files").and_then(|f| f.as_object()) {
        for (key, raw) in map {
            if let Ok(mut meta) = serde_json::from_value::<FileMeta>(raw.clone()) {
                if meta.id.is_empty() {
                    meta.id = key.clone();
                }
                file_order.push(meta.id.clone());
                files.insert(meta.id.clone(), meta);
            }
        }
    }
    if files.is_empty() {
        return Resp::Empty(204);
    }
    let total_size: u64 = files.values().map(|f| f.size).sum();
    let session_id = random_hex(8);
    let mut tokens = HashMap::new();
    for id in &file_order {
        tokens.insert(id.clone(), random_hex(8));
    }

    let session = Session {
        id: session_id.clone(),
        sender: sender.clone(),
        sender_ip: peer_ip.unwrap_or(IpAddr::from([0, 0, 0, 0])),
        files,
        file_order,
        tokens: tokens.clone(),
        decision: Decision::Pending,
        received: Default::default(),
        saved: Vec::new(),
        total_size,
        received_size: 0,
        last_progress_emit: Instant::now() - Duration::from_secs(1),
    };

    state.emit(json!({
        "type": "incoming",
        "sessionId": session_id,
        "from": {
            "alias": if sender.alias.is_empty() { "Unknown".to_string() } else { sender.alias.clone() },
            "fingerprint": sender.fingerprint,
            "deviceType": sender.device_type,
            "deviceModel": sender.device_model,
        },
        "files": session.file_order.iter().filter_map(|id| session.files.get(id)).map(|f| json!({
            "id": f.id, "fileName": f.file_name, "size": f.size, "fileType": f.file_type
        })).collect::<Vec<_>>(),
        "totalSize": total_size,
    }));

    let pair = Arc::new((
        Mutex::new(Pending {
            decision: Decision::Pending,
            session: Some(session),
            last_activity: Instant::now(),
        }),
        Condvar::new(),
    ));
    state.sessions.lock().unwrap().insert(session_id.clone(), pair.clone());

    let (lock, cvar) = &*pair;
    let mut guard = lock.lock().unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    let auto_accept = std::env::var("LS_AUTO_ACCEPT").is_ok();
    let started = Instant::now();
    while guard.decision == Decision::Pending {
        if auto_accept && started.elapsed() >= Duration::from_millis(400) {
            guard.decision = Decision::Accepted;
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let (g, _) = cvar.wait_timeout(guard, remaining.min(Duration::from_millis(200))).unwrap();
        guard = g;
    }
    let decision = guard.decision;
    guard.last_activity = Instant::now();
    drop(guard);

    match decision {
        Decision::Accepted => {
            let mut files_out = serde_json::Map::new();
            for (id, token) in tokens {
                files_out.insert(id, Value::String(token));
            }
            Resp::Json(200, json!({"sessionId": session_id, "files": files_out}))
        }
        _ => {
            state.sessions.lock().unwrap().remove(&session_id);
            Resp::Empty(403)
        }
    }
}

fn handle_upload_body<R: std::io::BufRead>(
    reader: &mut R,
    head: &RequestHead,
    state: &Arc<AppState>,
    peer_ip: Option<IpAddr>,
) -> u16 {
    let session_id = head.query.get("sessionId").cloned().unwrap_or_default();
    let file_id = head.query.get("fileId").cloned().unwrap_or_default();
    let token = head.query.get("token").cloned().unwrap_or_default();
    if session_id.is_empty() || file_id.is_empty() || token.is_empty() {
        return 400;
    }
    let pair = match state.sessions.lock().unwrap().get(&session_id).cloned() {
        Some(p) => p,
        None => return 403,
    };

    let (save_name, mime, expected_size, sender_alias) = {
        let mut pend = pair.0.lock().unwrap();
        if pend.decision != Decision::Accepted {
            return 403;
        }
        let session = match pend.session.as_mut() {
            Some(s) => s,
            None => return 500,
        };
        if let Some(peer) = peer_ip {
            if session.sender_ip != IpAddr::from([0, 0, 0, 0]) && session.sender_ip != peer {
                return 403;
            }
        }
        if session.tokens.get(&file_id).map(|t| t != &token).unwrap_or(true) {
            return 403;
        }
        let meta = match session.files.get(&file_id) {
            Some(m) => m.clone(),
            None => return 400,
        };
        let tuple = (
            meta.file_name.clone(),
            meta.file_type.clone(),
            meta.size,
            session.sender.alias.clone(),
        );
        pend.last_activity = Instant::now();
        tuple
    };

    let cfg = state.config();
    let dir = std::path::PathBuf::from(&cfg.save_dir);
    let _ = std::fs::create_dir_all(&dir);
    let path = unique_path(&dir, &sanitize_filename(&save_name));
    let mut file = match File::create(&path) {
        Ok(f) => f,
        Err(_) => return 500,
    };

    let mut body = BodyReader::new(head, reader);
    let mut buf = vec![0u8; 256 * 1024];
    let mut written: u64 = 0;
    loop {
        let n = match body.read_into(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                let _ = std::fs::remove_file(&path);
                return 400;
            }
        };
        if file.write_all(&buf[..n]).is_err() {
            let _ = std::fs::remove_file(&path);
            return 500;
        }
        written += n as u64;

        let mut pend = pair.0.lock().unwrap();
        if pend.decision != Decision::Accepted {
            drop(pend);
            let _ = std::fs::remove_file(&path);
            return 403;
        }
        pend.last_activity = Instant::now();
        let emit = {
            let s = pend.session.as_mut().unwrap();
            s.received_size += n as u64;
            let throttle = s.last_progress_emit.elapsed() >= Duration::from_millis(100);
            if throttle {
                s.last_progress_emit = Instant::now();
            }
            throttle.then(|| {
                json!({
                    "type": "progress",
                    "direction": "receive",
                    "sessionId": s.id,
                    "fileId": file_id,
                    "fileName": save_name,
                    "transferred": written,
                    "total": expected_size,
                    "overallTransferred": s.received_size,
                    "overallTotal": s.total_size,
                    "peer": sender_alias,
                })
            })
        };
        drop(pend);
        if let Some(ev) = emit {
            state.emit(ev);
        }
    }
    let _ = file.flush();
    drop(file);

    if expected_size > 0 && written != expected_size {
        let _ = std::fs::remove_file(&path);
        return 422;
    }

    let (finished_event, all_done) = {
        let mut pend = pair.0.lock().unwrap();
        let s = pend.session.as_mut().unwrap();
        s.received.insert(file_id.clone());
        s.saved.push(json!({
            "path": path.to_string_lossy(),
            "fileName": save_name,
            "fileType": mime,
            "size": written,
        }));
        let all = s.received.len() >= s.files.len();
        let ev = if all {
            Some(json!({
                "type": "finished",
                "direction": "receive",
                "sessionId": s.id,
                "peer": s.sender.alias,
                "files": s.saved,
                "totalSize": s.total_size,
            }))
        } else {
            None
        };
        (ev, all)
    };
    if all_done {
        state.sessions.lock().unwrap().remove(&session_id);
    }
    if let Some(ev) = finished_event {
        state.emit(ev);
    }
    200
}

pub fn accept_session(state: &Arc<AppState>, session_id: &str) {
    let pair_opt = state.sessions.lock().unwrap().get(session_id).cloned();
    if let Some(pair) = pair_opt {
        let mut pend = pair.0.lock().unwrap();
        if pend.decision == Decision::Pending {
            pend.decision = Decision::Accepted;
            pend.last_activity = Instant::now();
            pair.1.notify_all();
            drop(pend);
            state.emit(json!({"type":"session-decided","sessionId":session_id,"accepted":true}));
        }
    }
}

pub fn decline_session(state: &Arc<AppState>, session_id: &str) {
    let pair_opt = state.sessions.lock().unwrap().get(session_id).cloned();
    if let Some(pair) = pair_opt {
        let mut pend = pair.0.lock().unwrap();
        match pend.decision {
            Decision::Pending => {
                pend.decision = Decision::Declined;
                pair.1.notify_all();
                drop(pend);
                state.emit(json!({"type":"session-decided","sessionId":session_id,"accepted":false}));
            }
            Decision::Accepted => {
                pend.decision = Decision::Cancelled;
                drop(pend);
                state.sessions.lock().unwrap().remove(session_id);
                state.emit(json!({"type":"receive-cancelled","sessionId":session_id}));
            }
            _ => {}
        }
    }
}

fn cancel_receive(state: &Arc<AppState>, session_id: &str) {
    let pair_opt = state.sessions.lock().unwrap().get(session_id).cloned();
    if let Some(pair) = pair_opt {
        let mut pend = pair.0.lock().unwrap();
        if pend.decision != Decision::Cancelled {
            pend.decision = Decision::Cancelled;
            pair.1.notify_all();
            drop(pend);
            state.sessions.lock().unwrap().remove(session_id);
            state.emit(json!({"type":"receive-cancelled","sessionId":session_id}));
        }
    }
}

// ---------------------------------------------------------------------------
// Share via link (Download API)
// ---------------------------------------------------------------------------

fn share_pin_ok(share: &ShareSession, query: &HashMap<String, String>) -> bool {
    share.pin.is_empty() || query.get("pin").map(|p| p == &share.pin).unwrap_or(false)
}

fn handle_prepare_download(state: &Arc<AppState>, head: &RequestHead) -> Resp {
    let share = { state.share.lock().unwrap().clone() };
    let Some(share) = share else {
        return Resp::Empty(403);
    };
    if !share_pin_ok(&share, &head.query) {
        return Resp::Empty(401);
    }
    let files: serde_json::Map<String, Value> = share
        .files
        .iter()
        .map(|f| {
            (
                f.id.clone(),
                json!({"id": f.id, "fileName": f.file_name, "size": f.size, "fileType": f.file_type}),
            )
        })
        .collect();
    Resp::Json(
        200,
        json!({
            "info": serde_json::to_value(state.self_info()).unwrap_or_else(|_| json!({})),
            "sessionId": share.id,
            "files": files,
        }),
    )
}

fn handle_download(state: &Arc<AppState>, head: &RequestHead) -> Resp {
    let share = { state.share.lock().unwrap().clone() };
    let Some(share) = share else {
        return Resp::Empty(403);
    };
    if !share_pin_ok(&share, &head.query) {
        return Resp::Empty(401);
    }
    let sid = head.query.get("sessionId").cloned().unwrap_or_default();
    if sid != share.id {
        return Resp::Empty(403);
    }
    let fid = head.query.get("fileId").cloned().unwrap_or_default();
    match share.files.iter().find(|f| f.id == fid) {
        Some(f) => Resp::File {
            path: PathBuf::from(&f.path),
            mime: f.file_type.clone(),
            name: f.file_name.clone(),
        },
        None => Resp::Empty(404),
    }
}

pub fn link_port(state: &AppState) -> u16 {
    state.config().port.saturating_add(3).min(65535)
}

pub fn share_url(state: &AppState) -> String {
    let ip = crate::util::local_ipv4_addresses()
        .first()
        .map(|i| i.to_string())
        .unwrap_or_else(|| "127.0.0.1".into());
    format!("http://{}:{}/", ip, link_port(state))
}

pub fn start_share(state: &Arc<AppState>, mut files: Vec<SharedFile>, pin: String) -> Value {
    for f in files.iter_mut() {
        if f.size == 0 {
            f.size = std::fs::metadata(&f.path).map(|m| m.len()).unwrap_or(0);
        }
        if f.file_type.is_empty() {
            f.file_type = crate::util::mime_from_name(&f.file_name).to_string();
        }
    }
    let id = random_hex(8);
    *state.share.lock().unwrap() = Some(ShareSession {
        id: id.clone(),
        files: files.clone(),
        pin,
        created: Instant::now(),
    });
    discovery::announce(state);
    let url = share_url(state);
    json!({"sessionId": id, "url": url, "qrSvg": qr_svg(&url), "count": files.len()})
}

pub fn stop_share(state: &Arc<AppState>) {
    *state.share.lock().unwrap() = None;
    discovery::announce(state);
}

pub fn share_status(state: &Arc<AppState>) -> Value {
    let share = state.share.lock().unwrap().clone();
    match share {
        Some(s) => {
            let url = share_url(state);
            json!({
            "active": true,
            "sessionId": s.id,
            "url": url,
            "qrSvg": qr_svg(&url),
            "pinRequired": !s.pin.is_empty(),
            "files": s.files.iter().map(|f| json!({
                "fileName": f.file_name, "size": f.size, "fileType": f.file_type
            })).collect::<Vec<_>>(),
        })
        }
        None => json!({"active": false}),
    }
}

/// Plain-HTTP page + Download API for browsers (self-signed HTTPS is not
/// accepted by browsers, so link sharing runs on its own port).
pub fn start_link_server(state: Arc<AppState>) {
    let port = link_port(&state);
    thread::spawn(move || {
        let listener = match TcpListener::bind(("0.0.0.0", port)) {
            Ok(l) => l,
            Err(e) => {
                state.emit(json!({"type":"error","message":format!("Link server failed on port {}: {}", port, e)}));
                return;
            }
        };
        for stream in listener.incoming() {
            if !state.running.load(Ordering::SeqCst) {
                break;
            }
            if let Ok(stream) = stream {
                let s = state.clone();
                thread::spawn(move || {
                    let _ = handle_link_connection(stream, s);
                });
            }
        }
    });
}

fn handle_link_connection(
    mut stream: std::net::TcpStream,
    state: Arc<AppState>,
) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let mut reader = BufReader::new(stream.try_clone()?);
    let head = match http::read_head(&mut reader) {
        Ok(h) => h,
        Err(_) => return Ok(()),
    };
    let resp = if head.method == "GET" && head.path == "/" {
        Resp::Html(200, share_page(&state, &head.query))
    } else if head.method == "POST" && head.path == format!("{}/prepare-download", API) {
        handle_prepare_download(&state, &head)
    } else if head.method == "GET" && head.path == format!("{}/download", API) {
        handle_download(&state, &head)
    } else if head.method == "POST" && head.path == "/browser-upload" {
        let peer = stream.peer_addr().ok().map(|p| p.ip());
        handle_browser_upload(&mut reader, &head, &state, peer)
    } else {
        Resp::Empty(404)
    };
    drop(reader);
    write_resp(&mut stream, resp);
    Ok(())
}


fn share_page(state: &Arc<AppState>, query: &HashMap<String, String>) -> String {
    let share = state.share.lock().unwrap().clone();
    let alias = html_escape(&state.config().alias);
    let mut content = String::new();
    if let Some(s) = share {
        if !s.pin.is_empty() && query.get("pin") != Some(&s.pin) {
            content.push_str(
                "<p class='muted'>This link is PIN protected.</p>\
                 <form method='get'><input name='pin' inputmode='numeric' autofocus placeholder='PIN'>\
                 <button>Unlock</button></form>",
            );
        } else {
            let pin_q = if s.pin.is_empty() {
                String::new()
            } else {
                format!("&pin={}", http::percent_encode(&s.pin))
            };
            content.push_str(&format!(
                "<h2>{} file(s) from {}</h2><ul>",
                s.files.len(),
                alias
            ));
            for f in &s.files {
                content.push_str(&format!(
                    "<li><a href=\"/api/localsend/v2/download?sessionId={}&fileId={}{}\">{}</a><span>{}</span></li>",
                    http::percent_encode(&s.id),
                    http::percent_encode(&f.id),
                    pin_q,
                    html_escape(&f.file_name),
                    human_size(f.size)
                ));
            }
            content.push_str("</ul>");
        }
    }

    if let Some(br) = state.browser_receive.lock().unwrap().clone() {
        content.push_str(&upload_section(&br));
    }
    if content.is_empty() {
        content.push_str(
            "<p class='muted'>Nothing is active right now.</p>\
             <p class='muted'>Open RustySend and choose “Share via link” or “Receive via link”.</p>",
        );
    }
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>RustySend</title>
<style>
:root{{color-scheme:dark}}
*{{box-sizing:border-box}}
body{{margin:0;min-height:100vh;background:#0e1512;color:#e8f2ec;font-family:system-ui,-apple-system,Roboto,sans-serif;display:flex;align-items:center;justify-content:center;padding:24px}}
main{{width:min(560px,100%);background:#161f1b;border-radius:24px;padding:28px;box-shadow:0 18px 48px rgba(0,0,0,.45)}}
h1{{margin:0 0 4px;font-size:24px;letter-spacing:-.3px}}
h2{{font-size:16px;margin:22px 0 10px}}
.brand{{display:flex;align-items:center;gap:10px;margin-bottom:4px}}
.mark{{width:38px;height:38px;border-radius:12px;background:linear-gradient(140deg,#19d68f,#0fbf7c);display:grid;place-items:center;color:#04140c;font-weight:800;font-size:20px}}
.muted{{color:#94a79c;font-size:13.5px}}
ul{{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:8px}}
li{{display:flex;justify-content:space-between;gap:12px;align-items:center;background:#1e2a24;border-radius:14px;padding:12px 14px}}
li a{{color:#19d68f;text-decoration:none;font-weight:600;word-break:break-all}}
li span{{color:#94a79c;font-size:12px;white-space:nowrap}}
form{{display:flex;gap:8px;margin-top:16px}}
.upload{{display:flex;flex-direction:column;gap:10px;margin-bottom:10px}}
input[type=file]{{color:#94a79c;font-size:13px;background:none;border:0;padding:0}}
#out{{list-style:none;margin:12px 0 0;padding:0}}
#out li{{background:none;padding:4px 0;font-size:12.5px;color:#94a79c;justify-content:flex-start}}
input{{flex:1;background:#1e2a24;border:1.5px solid #2a3a32;border-radius:12px;color:#e8f2ec;font-size:16px;padding:12px;outline:none}}
input:focus{{border-color:#19d68f}}
button{{background:#19d68f;color:#04140c;border:0;border-radius:12px;font-weight:700;font-size:14px;padding:0 18px}}
footer{{margin-top:22px;color:#5f7268;font-size:11.5px}}
</style></head><body><main>
<div class="brand"><span class="mark">↑</span><h1>RustySend</h1></div>
<p class="muted">Local file sharing · {}</p>
{}
<footer>Served by RustySend on this device. No files leave your local network.</footer>
</main></body></html>"#,
        alias, content
    )
}

// ---------------------------------------------------------------------------
// Receive via link (browser uploads to this device)
// ---------------------------------------------------------------------------

pub fn start_browser_receive(state: &Arc<AppState>, pin: String, auto_accept: bool) -> Value {
    *state.browser_receive.lock().unwrap() = Some(BrowserReceive {
        pin,
        auto_accept,
        created: Instant::now(),
    });
    browser_receive_status(state)
}

pub fn update_browser_receive(state: &Arc<AppState>, pin: String, auto_accept: bool) -> Value {
    start_browser_receive(state, pin, auto_accept)
}

pub fn stop_browser_receive(state: &Arc<AppState>) {
    *state.browser_receive.lock().unwrap() = None;
}

pub fn browser_receive_status(state: &Arc<AppState>) -> Value {
    let br = state.browser_receive.lock().unwrap().clone();
    match br {
        Some(b) => {
            let port = link_port(state);
            let urls: Vec<Value> = crate::util::local_ipv4_addresses()
                .iter()
                .filter(|ip| !ip.is_loopback())
                .map(|ip| {
                    let url = format!("http://{}:{}/", ip, port);
                    json!({"url": url, "qrSvg": qr_svg(&url)})
                })
                .collect();
            json!({
                "active": true,
                "autoAccept": b.auto_accept,
                "pinRequired": !b.pin.is_empty(),
                "encryption": false,
                "urls": urls,
            })
        }
        None => json!({"active": false, "urls": []}),
    }
}

fn handle_browser_upload(
    reader: &mut BufReader<std::net::TcpStream>,
    head: &RequestHead,
    state: &Arc<AppState>,
    peer_ip: Option<IpAddr>,
) -> Resp {
    let br = { state.browser_receive.lock().unwrap().clone() };
    let Some(br) = br else {
        return Resp::Empty(403);
    };
    let pin = head.query.get("pin").cloned().unwrap_or_default();
    if !br.pin.is_empty() && pin != br.pin {
        return Resp::Empty(401);
    }
    let name = sanitize_filename(&head.query.get("name").cloned().unwrap_or_else(|| "file".into()));
    let size = head.content_length().unwrap_or(0);
    let mime = crate::util::mime_from_name(&name).to_string();
    let session_id = random_hex(8);
    let sender = DeviceInfo {
        alias: "Browser".into(),
        device_type: Some("web".into()),
        protocol: "http".into(),
        port: link_port(state),
        ..Default::default()
    };
    let meta = FileMeta {
        id: "f1".into(),
        file_name: name.clone(),
        size,
        file_type: mime.clone(),
        sha256: None,
        preview: None,
        metadata: None,
    };
    let session = Session {
        id: session_id.clone(),
        sender: sender.clone(),
        sender_ip: peer_ip.unwrap_or(IpAddr::from([0, 0, 0, 0])),
        files: [("f1".to_string(), meta)].into(),
        file_order: vec!["f1".into()],
        tokens: HashMap::new(),
        decision: Decision::Pending,
        received: Default::default(),
        saved: Vec::new(),
        total_size: size,
        received_size: 0,
        last_progress_emit: Instant::now() - Duration::from_secs(1),
    };
    if !br.auto_accept {
        state.emit(json!({
            "type": "incoming",
            "mode": "browser",
            "sessionId": session_id,
            "from": {"alias": "Browser", "deviceType": "web", "fingerprint": "", "deviceModel": "Web browser"},
            "files": [{"id": "f1", "fileName": name, "size": size, "fileType": mime}],
            "totalSize": size
        }));
    }
    let pair: Arc<(Mutex<Pending>, Condvar)> = Arc::new((
        Mutex::new(Pending {
            decision: if br.auto_accept { Decision::Accepted } else { Decision::Pending },
            session: Some(session),
            last_activity: Instant::now(),
        }),
        Condvar::new(),
    ));
    state.sessions.lock().unwrap().insert(session_id.clone(), pair.clone());

    if !br.auto_accept {
        let (lock, cvar) = &*pair;
        let mut guard = lock.lock().unwrap();
        let deadline = Instant::now() + Duration::from_secs(180);
        while guard.decision == Decision::Pending {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (g, _) = cvar.wait_timeout(guard, remaining).unwrap();
            guard = g;
        }
        let decision = guard.decision;
        drop(guard);
        if decision != Decision::Accepted {
            state.sessions.lock().unwrap().remove(&session_id);
            return Resp::Empty(403);
        }
    }

    let dir = std::path::PathBuf::from(state.config().save_dir);
    let _ = std::fs::create_dir_all(&dir);
    let path = unique_path(&dir, &name);
    let mut file = match File::create(&path) {
        Ok(f) => f,
        Err(_) => return Resp::Empty(500),
    };

    let mut body = BodyReader::new(head, reader);
    let mut buf = vec![0u8; 256 * 1024];
    let mut written: u64 = 0;
    loop {
        let n = match body.read_into(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                let _ = std::fs::remove_file(&path);
                return Resp::Empty(400);
            }
        };
        if file.write_all(&buf[..n]).is_err() {
            let _ = std::fs::remove_file(&path);
            return Resp::Empty(500);
        }
        written += n as u64;
        let mut pend = pair.0.lock().unwrap();
        if pend.decision != Decision::Accepted {
            drop(pend);
            let _ = std::fs::remove_file(&path);
            return Resp::Empty(403);
        }
        pend.last_activity = Instant::now();
        let emit = {
            let s = pend.session.as_mut().unwrap();
            s.received_size += n as u64;
            let throttle = s.last_progress_emit.elapsed() >= Duration::from_millis(100);
            if throttle {
                s.last_progress_emit = Instant::now();
            }
            throttle.then(|| {
                json!({
                    "type": "progress",
                    "direction": "receive",
                    "sessionId": s.id,
                    "fileId": "f1",
                    "fileName": name,
                    "transferred": written,
                    "total": size,
                    "overallTransferred": s.received_size,
                    "overallTotal": s.total_size,
                    "peer": "Browser",
                })
            })
        };
        drop(pend);
        if let Some(ev) = emit {
            state.emit(ev);
        }
    }
    let _ = file.flush();
    drop(file);
    if size > 0 && written != size {
        let _ = std::fs::remove_file(&path);
        return Resp::Empty(422);
    }
    let finished = json!({
        "type": "finished",
        "direction": "receive",
        "sessionId": session_id,
        "peer": "Browser",
        "files": [{"path": path.to_string_lossy(), "fileName": name, "fileType": mime, "size": written}],
        "totalSize": written,
    });
    state.sessions.lock().unwrap().remove(&session_id);
    state.emit(finished);
    Resp::Json(200, json!({"ok": true, "fileName": name}))
}

fn upload_section(br: &BrowserReceive) -> String {
    let pin_field = if br.pin.is_empty() {
        String::new()
    } else {
        "<div class='up-pin'><input id='pin' inputmode='numeric' maxlength='6' placeholder='Enter PIN'></div>".to_string()
    };
    let template = r#"<h2 class="up-h2">Send files to this device</h2>
<style>
.up-h2 { font-size: 17px; margin: 24px 0 12px; }
.up-wrap { display: flex; flex-direction: column; gap: 12px; }
.up-drop { border: 2px dashed #2a3a32; border-radius: 20px; padding: 32px 16px; text-align: center; cursor: pointer; transition: border-color .15s ease, background .15s ease, transform .12s ease; display: flex; flex-direction: column; align-items: center; gap: 6px; min-height: 170px; justify-content: center; }
.up-drop:hover, .up-drop.over { border-color: #19d68f; background: rgba(25, 214, 143, .08); }
.up-drop:active { transform: scale(.99); }
.up-drop svg { width: 44px; height: 44px; color: #19d68f; margin-bottom: 4px; }
.up-title { margin: 0; font-weight: 700; font-size: 15.5px; }
.up-sub { margin: 0; color: #94a79c; font-size: 12.5px; }
.up-pin input { width: 100%; background: #1e2a24; border: 1.5px solid #2a3a32; border-radius: 12px; color: #e8f2ec; font-size: 16px; padding: 12px; outline: none; letter-spacing: 6px; text-align: center; }
.up-pin input:focus { border-color: #19d68f; }
.up-selected { display: flex; flex-direction: column; gap: 6px; }
.up-chip { display: flex; align-items: center; gap: 10px; background: #1e2a24; border-radius: 12px; padding: 9px 12px; font-size: 13px; }
.up-chip > span:first-child { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.up-chip-size { color: #94a79c; font-size: 11.5px; white-space: nowrap; }
.up-chip button { background: none; border: 0; color: #94a79c; font-size: 19px; line-height: 1; padding: 0 4px; cursor: pointer; }
.up-btn { width: 100%; height: 54px; border: 0; border-radius: 16px; background: #19d68f; color: #04140c; font-size: 16px; font-weight: 800; cursor: pointer; transition: opacity .15s ease, transform .12s ease; letter-spacing: .2px; }
.up-btn:disabled { opacity: .38; cursor: default; }
.up-btn:not(:disabled):active { transform: scale(.98); }
.up-btn:not(:disabled):hover { filter: brightness(1.05); }
.up-list { display: flex; flex-direction: column; gap: 10px; }
.up-item { background: #1e2a24; border-radius: 14px; padding: 12px 14px; animation: upIn .2s ease; }
@keyframes upIn { from { opacity: 0; transform: translateY(4px); } to { opacity: 1; transform: none; } }
.up-item-head { display: flex; justify-content: space-between; gap: 12px; font-size: 13px; font-weight: 600; }
.up-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.up-meta { color: #94a79c; font-weight: 400; font-size: 11.5px; white-space: nowrap; }
.up-bar { height: 8px; border-radius: 99px; background: #141c18; overflow: hidden; margin: 9px 0 7px; }
.up-bar span { display: block; height: 100%; width: 0; border-radius: 99px; background: linear-gradient(90deg, #19d68f, #0fbf7c); transition: width .15s linear; }
.up-status { color: #94a79c; font-size: 11.5px; }
.up-status.done { color: #19d68f; font-weight: 600; }
.up-status.fail { color: #ff6b6f; font-weight: 600; }
.up-h3 { font-size: 12px; color: #94a79c; margin: 8px 0 2px; font-weight: 600; text-transform: uppercase; letter-spacing: .6px; }
.up-history { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
.up-history li { background: none; padding: 3px 0; font-size: 12px; color: #94a79c; display: flex; justify-content: space-between; gap: 10px; border-radius: 0; }
.up-history .ok { color: #19d68f; }
.up-history .bad { color: #ff6b6f; }
@media (min-width: 560px) { .up-drop { min-height: 210px; padding: 40px 20px; } }
</style>
<div class="up-wrap">
  <div class="up-drop" id="drop">
    <svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M12 16V4M12 4 7 9M12 4l5 5" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M5 15v3a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-3" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>
    <p class="up-title">Drop files here</p>
    <p class="up-sub">or tap to browse</p>
    <input id="pick" type="file" multiple hidden>
  </div>
  __PIN__
  <div class="up-selected" id="selected"></div>
  <button id="go" class="up-btn" disabled>Upload</button>
  <div class="up-list" id="out"></div>
  <div id="historyWrap" hidden>
    <h3 class="up-h3">History</h3>
    <ul class="up-history" id="history"></ul>
  </div>
</div>
<script>
(function () {
  'use strict';
  var pick = document.getElementById('pick');
  var drop = document.getElementById('drop');
  var go = document.getElementById('go');
  var sel = document.getElementById('selected');
  var out = document.getElementById('out');
  var pinEl = document.getElementById('pin');
  var files = [];

  function fmt(n) {
    n = Number(n) || 0;
    if (n < 1000) return n + ' B';
    var units = ['KB', 'MB', 'GB', 'TB'];
    var v = n / 1000, i = 0;
    while (v >= 1000 && i < units.length - 1) { v /= 1000; i++; }
    return (v >= 100 ? Math.round(v) : v.toFixed(1)) + ' ' + units[i];
  }
  function esc(s) {
    return String(s).replace(/[&<>"']/g, function (c) {
      return {'&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'}[c];
    });
  }
  function renderSelected() {
    sel.innerHTML = files.map(function (f, i) {
      return '<div class="up-chip"><span>' + esc(f.name) + '</span><span class="up-chip-size">' + fmt(f.size) + '</span><button data-i="' + i + '" aria-label="Remove">&times;</button></div>';
    }).join('');
    Array.prototype.forEach.call(sel.querySelectorAll('button'), function (b) {
      b.onclick = function () { files.splice(Number(b.dataset.i), 1); renderSelected(); };
    });
    go.disabled = files.length === 0;
    go.textContent = files.length ? 'Upload ' + files.length + ' file' + (files.length > 1 ? 's' : '') : 'Upload';
  }
  function addFiles(list) {
    Array.prototype.forEach.call(list || [], function (f) {
      if (!files.some(function (x) { return x.name === f.name && x.size === f.size; })) files.push(f);
    });
    renderSelected();
  }
  drop.addEventListener('click', function () { pick.click(); });
  pick.addEventListener('change', function () { addFiles(pick.files); pick.value = ''; });
  drop.addEventListener('dragover', function (e) { e.preventDefault(); drop.classList.add('over'); });
  drop.addEventListener('dragleave', function () { drop.classList.remove('over'); });
  drop.addEventListener('drop', function (e) {
    e.preventDefault();
    drop.classList.remove('over');
    addFiles(e.dataTransfer.files);
  });

  var history = [];
  try { history = JSON.parse(localStorage.getItem('rustysend_upload_history') || '[]'); } catch (e) { history = []; }
  function renderHistory() {
    var wrap = document.getElementById('historyWrap');
    var ul = document.getElementById('history');
    wrap.hidden = history.length === 0;
    ul.innerHTML = history.map(function (h) {
      var t = new Date(h.time).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
      return '<li><span>' + esc(h.name) + '</span><span>' + fmt(h.size) + ' &middot; <b class="' + (h.ok ? 'ok' : 'bad') + '">' + (h.ok ? 'done' : 'failed') + '</b> &middot; ' + t + '</span></li>';
    }).join('');
  }
  renderHistory();
  function addHistory(f, ok) {
    history.unshift({ name: f.name, size: f.size, ok: ok, time: Date.now() });
    history = history.slice(0, 20);
    try { localStorage.setItem('rustysend_upload_history', JSON.stringify(history)); } catch (e) {}
    renderHistory();
  }

  function uploadOne(f, pin) {
    var row = document.createElement('div');
    row.className = 'up-item';
    row.innerHTML = '<div class="up-item-head"><span class="up-name">' + esc(f.name) + '</span><span class="up-meta">' + fmt(f.size) + '</span></div><div class="up-bar"><span></span></div><div class="up-status">Waiting&hellip;</div>';
    out.insertBefore(row, out.firstChild);
    var bar = row.querySelector('.up-bar span');
    var status = row.querySelector('.up-status');
    var started = Date.now();
    var xhr = new XMLHttpRequest();
    xhr.open('POST', '/browser-upload?name=' + encodeURIComponent(f.name) + '&pin=' + encodeURIComponent(pin));
    xhr.upload.onprogress = function (e) {
      if (!e.lengthComputable) return;
      var pct = Math.round((e.loaded / e.total) * 100);
      bar.style.width = pct + '%';
      var secs = (Date.now() - started) / 1000;
      var speed = secs > 0.2 ? e.loaded / secs : 0;
      status.textContent = pct + '% · ' + fmt(e.loaded) + ' / ' + fmt(e.total) + (speed > 0 ? ' &middot; ' + fmt(speed) + '/s' : '');
    };
    xhr.onload = function () {
      var ok = xhr.status >= 200 && xhr.status < 300;
      if (ok) {
        bar.style.width = '100%';
        status.textContent = 'Done · ' + fmt(f.size);
        status.className = 'up-status done';
      } else if (xhr.status === 401) {
        status.textContent = 'Wrong PIN';
        status.className = 'up-status fail';
      } else {
        status.textContent = 'Failed (' + xhr.status + ')';
        status.className = 'up-status fail';
      }
      addHistory(f, ok);
    };
    xhr.onerror = function () {
      status.textContent = 'Network error';
      status.className = 'up-status fail';
      addHistory(f, false);
    };
    xhr.send(f);
  }

  go.addEventListener('click', function () {
    var pin = pinEl ? pinEl.value : '';
    var queue = files.slice();
    files = [];
    renderSelected();
    queue.forEach(function (f) { uploadOne(f, pin); });
  });
})();
</script>"#;
    template.replace("__PIN__", &pin_field)
}
