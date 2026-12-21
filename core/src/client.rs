use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::http;
use crate::state::{
    AppState, Decision, DeviceInfo, FileMeta, KnownDevice, Pending, SendJob, Session,
};
use crate::util::{mime_from_name, random_hex, sanitize_filename, unique_path};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocalFile {
    pub path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub size: u64,
}

fn find_device(state: &AppState, fingerprint: &str) -> Option<KnownDevice> {
    state.devices.lock().unwrap().get(fingerprint).cloned()
}

pub fn send(
    state: Arc<AppState>,
    fingerprint: &str,
    mut files: Vec<LocalFile>,
    pin: Option<String>,
    text: Option<String>,
) -> String {
    let job_id = random_hex(6);
    if let Some(text) = text.filter(|t| !t.is_empty()) {
        let dir = std::env::temp_dir().join("ls_outbox");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("message.txt");
        if std::fs::write(&path, text.as_bytes()).is_ok() {
            files.push(LocalFile {
                path: path.to_string_lossy().into_owned(),
                name: "message.txt".into(),
                mime: "text/plain".into(),
                size: text.as_bytes().len() as u64,
            });
        }
    }
    for f in files.iter_mut() {
        if f.name.is_empty() {
            f.name = std::path::Path::new(&f.path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".into());
        }
        if f.mime.is_empty() {
            f.mime = mime_from_name(&f.name).to_string();
        }
        if f.size == 0 {
            f.size = std::fs::metadata(&f.path).map(|m| m.len()).unwrap_or(0);
        }
    }
    let job = Arc::new(SendJob { cancelled: AtomicBool::new(false) });
    state.send_jobs.lock().unwrap().insert(job_id.clone(), job.clone());

    let target = find_device(&state, fingerprint);
    let job_id_clone = job_id.clone();
    thread::spawn(move || {
        let result = run_send(&state, &job, &job_id_clone, target, files, pin);
        if let Err(e) = result {
            state.emit(json!({"type":"error","message":e,"jobId":job_id_clone}));
        }
        state.send_jobs.lock().unwrap().remove(&job_id_clone);
    });
    job_id
}

fn run_send(
    state: &Arc<AppState>,
    job: &Arc<SendJob>,
    job_id: &str,
    target: Option<KnownDevice>,
    files: Vec<LocalFile>,
    pin: Option<String>,
) -> Result<(), String> {
    let target = target.ok_or_else(|| "Device not found".to_string())?;
    let host = target.ip.clone();
    let port = target.info.port;
    let alias = target.info.alias.clone();
    let tls = target.info.protocol.eq_ignore_ascii_case("https");

    if files.is_empty() {
        return Err("No files selected".into());
    }

    let me = state.self_info();
    let mut file_map = serde_json::Map::new();
    let mut entries: Vec<(String, LocalFile)> = Vec::new();
    for f in &files {
        let id = random_hex(6);
        file_map.insert(
            id.clone(),
            json!({
                "id": id,
                "fileName": f.name,
                "size": f.size,
                "fileType": f.mime,
            }),
        );
        entries.push((id, f.clone()));
    }
    let payload = json!({
        "info": serde_json::to_value(&me).unwrap(),
        "files": file_map,
    });
    let mut path = "/api/localsend/v2/prepare-upload".to_string();
    if let Some(p) = pin.as_ref().filter(|p| !p.is_empty()) {
        path.push_str(&format!("?pin={}", http::percent_encode(p)));
    }
    let body = serde_json::to_vec(&payload).unwrap();
    let resp = http::request(&host, port, tls, "POST", &path, Some("application/json"), &body, Duration::from_secs(300))
        .map_err(|e| format!("Cannot reach {}: {}", alias, e))?;

    match resp.status {
        200 => {}
        204 => {
            state.emit(json!({"type":"send-finished","jobId":job_id,"target":alias,"files":[]}));
            return Ok(());
        }
        401 => {
            state.emit(json!({"type":"send-need-pin","jobId":job_id,"target":alias,"fingerprint":target.info.fingerprint}));
            return Ok(());
        }
        403 => {
            state.emit(json!({"type":"send-declined","jobId":job_id,"target":alias}));
            return Ok(());
        }
        409 => {
            state.emit(json!({"type":"send-busy","jobId":job_id,"target":alias}));
            return Ok(());
        }
        other => return Err(format!("Device replied with HTTP {}", other)),
    }

    let response: Value = serde_json::from_slice(&resp.body).map_err(|_| "Bad response".to_string())?;
    let session_id = response.get("sessionId").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let tokens = response.get("files").and_then(|v| v.as_object()).cloned().unwrap_or_default();
    state.emit(json!({"type":"send-accepted","jobId":job_id,"sessionId":session_id,"target":alias}));

    let total_size: u64 = files.iter().map(|f| f.size).sum();
    let overall = Arc::new(AtomicU64::new(0));
    let sent_files: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let first_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let mut work: Vec<(String, LocalFile, String)> = Vec::new();
    for (id, f) in entries {
        if let Some(token) = tokens.get(&id).and_then(|v| v.as_str()) {
            if !token.is_empty() {
                work.push((id, f, token.to_string()));
            }
        }
    }
    let worker_count = work.len().min(4).max(1);
    let queue = Arc::new(Mutex::new(work.into_iter()));
    let job_id_owned = job_id.to_string();
    let mut handles = Vec::new();
    for _ in 0..worker_count {
        let queue = queue.clone();
        let overall = overall.clone();
        let sent_files = sent_files.clone();
        let first_error = first_error.clone();
        let state = state.clone();
        let job = job.clone();
        let host = host.clone();
        let alias = alias.clone();
        let session_id = session_id.clone();
        let job_id_w = job_id_owned.clone();
        handles.push(thread::spawn(move || loop {
            if job.cancelled.load(Ordering::SeqCst) || first_error.lock().unwrap().is_some() {
                break;
            }
            let next = { queue.lock().unwrap().next() };
            let Some((id, f, token)) = next else {
                break;
            };
            let up_path = format!(
                "/api/localsend/v2/upload?sessionId={}&fileId={}&token={}",
                http::percent_encode(&session_id),
                http::percent_encode(&id),
                http::percent_encode(&token)
            );
            let mut transferred: u64 = 0;
            let mut last_emit = Instant::now() - Duration::from_secs(1);
            let result = upload_stream(&host, port, tls, &up_path, &f.path, &job.cancelled, |chunk| {
                transferred += chunk;
                let done = overall.fetch_add(chunk, Ordering::Relaxed) + chunk;
                if last_emit.elapsed() >= Duration::from_millis(100) {
                    last_emit = Instant::now();
                    state.emit(json!({
                        "type": "progress",
                        "direction": "send",
                        "jobId": job_id_w,
                        "sessionId": session_id,
                        "fileId": id,
                        "fileName": f.name,
                        "transferred": transferred,
                        "total": f.size,
                        "overallTransferred": done,
                        "overallTotal": total_size,
                        "peer": alias,
                    }));
                }
            });
            match result {
                Ok(200) => sent_files.lock().unwrap().push(
                    json!({"fileName": f.name, "size": f.size, "path": f.path}),
                ),
                Ok(code) => {
                    *first_error.lock().unwrap() = Some(format!("Upload failed with HTTP {}", code));
                    break;
                }
                Err(e) => {
                    if !job.cancelled.load(Ordering::SeqCst) {
                        *first_error.lock().unwrap() = Some(e);
                    }
                    break;
                }
            }
        }));
    }
    for h in handles {
        let _ = h.join();
    }

    if job.cancelled.load(Ordering::SeqCst) {
        let _ = http::request(
            &host,
            port,
            tls,
            "POST",
            &format!("/api/localsend/v2/cancel?sessionId={}", http::percent_encode(&session_id)),
            None,
            b"",
            Duration::from_secs(5),
        );
        state.emit(json!({"type":"send-cancelled","jobId":job_id,"sessionId":session_id}));
        return Ok(());
    }

    if let Some(err) = first_error.lock().unwrap().clone() {
        return Err(err);
    }

    let sent_files = sent_files.lock().unwrap().clone();
    state.emit(json!({"type":"send-finished","jobId":job_id,"sessionId":session_id,"target":alias,"files":sent_files}));
    Ok(())
}

fn upload_stream<F: FnMut(u64)>(
    host: &str,
    port: u16,
    tls: bool,
    path: &str,
    file_path: &str,
    cancelled: &AtomicBool,
    mut on_chunk: F,
) -> Result<u16, String> {
    let mut file = File::open(file_path).map_err(|e| format!("Cannot open {}: {}", file_path, e))?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut stream = crate::tls::connect(host, port, tls, Duration::from_secs(15))
        .map_err(|e| format!("Connection failed: {}", e))?;
    let head = format!(
        "POST {} HTTP/1.1\r\nHost: {}:{}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\nUser-Agent: LocalSend-Lite/1.0\r\n\r\n",
        path, host, port, size
    );
    stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if cancelled.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        on_chunk(n as u64);
    }
    stream.flush().ok();
    // Read the response status line.
    let mut resp = [0u8; 256];
    let n = stream.read(&mut resp).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&resp[..n]);
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    Ok(status)
}

pub fn cancel_send(state: &Arc<AppState>, job_id: &str) {
    if let Some(job) = state.send_jobs.lock().unwrap().get(job_id) {
        job.cancelled.store(true, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------------------
// Receive via link (Download API client)
// ---------------------------------------------------------------------------

pub fn receive_link(state: Arc<AppState>, url: String, pin: Option<String>) -> String {
    let job_id = random_hex(6);
    let st = state.clone();
    let thread_job = job_id.clone();
    thread::spawn(move || {
        if let Err(e) = run_receive_link(&st, &thread_job, &url, pin.as_deref()) {
            st.emit(json!({"type":"error","message":e,"jobId":thread_job}));
        }
    });
    job_id
}

fn parse_link(url: &str) -> Option<(String, u16, bool)> {
    let trimmed = url.trim();
    let (tls, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        (false, trimmed)
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    if authority.is_empty() {
        return None;
    }
    match authority.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => Some((h.to_string(), p.parse().ok()?, tls)),
        _ => Some((authority.to_string(), 53317, tls)),
    }
}

fn run_receive_link(
    state: &Arc<AppState>,
    job_id: &str,
    url: &str,
    pin: Option<&str>,
) -> Result<(), String> {
    let (host, port, tls) = parse_link(url).ok_or_else(|| "Invalid link".to_string())?;
    let mut path = "/api/localsend/v2/prepare-download".to_string();
    if let Some(p) = pin.filter(|p| !p.is_empty()) {
        path.push_str(&format!("?pin={}", http::percent_encode(p)));
    }
    let resp = http::request(&host, port, tls, "POST", &path, None, b"", Duration::from_secs(20))
        .map_err(|e| format!("Cannot reach link: {}", e))?;
    match resp.status {
        200 => {}
        401 => {
            state.emit(json!({"type":"link-need-pin","jobId":job_id,"url":url}));
            return Ok(());
        }
        403 => {
            state.emit(json!({"type":"link-declined","jobId":job_id}));
            return Ok(());
        }
        code => return Err(format!("Link server replied with HTTP {}", code)),
    }
    let value: Value =
        serde_json::from_slice(&resp.body).map_err(|_| "Bad link response".to_string())?;
    let info: DeviceInfo = value
        .get("info")
        .cloned()
        .and_then(|x| serde_json::from_value(x).ok())
        .unwrap_or_default();
    let remote_session = value
        .get("sessionId")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let files: Vec<FileMeta> = value
        .get("files")
        .and_then(|m| m.as_object())
        .map(|m| {
            m.values()
                .filter_map(|x| serde_json::from_value(x.clone()).ok())
                .collect()
        })
        .unwrap_or_default();

    let peer = if info.alias.is_empty() { "Link".to_string() } else { info.alias.clone() };
    if files.is_empty() {
        state.emit(json!({"type":"finished","direction":"receive","sessionId":remote_session,"peer":peer,"files":[],"totalSize":0}));
        return Ok(());
    }

    let total_size: u64 = files.iter().map(|f| f.size).sum();
    let sender_ip = host.parse().unwrap_or(std::net::IpAddr::from([0, 0, 0, 0]));
    let file_map: HashMap<String, FileMeta> =
        files.iter().map(|f| (f.id.clone(), f.clone())).collect();
    let file_order: Vec<String> = files.iter().map(|f| f.id.clone()).collect();
    let session = Session {
        id: remote_session.clone(),
        sender: info.clone(),
        sender_ip,
        files: file_map,
        file_order,
        tokens: HashMap::new(),
        decision: Decision::Pending,
        received: HashSet::new(),
        saved: Vec::new(),
        total_size,
        received_size: 0,
        last_progress_emit: Instant::now() - Duration::from_secs(1),
    };

    state.emit(json!({
        "type": "incoming",
        "mode": "link",
        "sessionId": remote_session,
        "from": {
            "alias": peer,
            "fingerprint": info.fingerprint,
            "deviceType": info.device_type,
            "deviceModel": info.device_model,
        },
        "files": files.iter().map(|f| json!({
            "id": f.id, "fileName": f.file_name, "size": f.size, "fileType": f.file_type
        })).collect::<Vec<_>>(),
        "totalSize": total_size,
    }));

    let pair: Arc<(Mutex<Pending>, Condvar)> = Arc::new((
        Mutex::new(Pending {
            decision: Decision::Pending,
            session: Some(session),
            last_activity: Instant::now(),
        }),
        Condvar::new(),
    ));
    state.sessions.lock().unwrap().insert(remote_session.clone(), pair.clone());

    let (lock, cvar) = &*pair;
    let mut guard = lock.lock().unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    let auto_accept = std::env::var("LS_AUTO_ACCEPT").is_ok();
    let started = Instant::now();
    while guard.decision == Decision::Pending {
        if auto_accept && started.elapsed() >= Duration::from_millis(300) {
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
    drop(guard);
    if decision != Decision::Accepted {
        state.sessions.lock().unwrap().remove(&remote_session);
        return Ok(());
    }

    let dir = std::path::PathBuf::from(state.config().save_dir);
    let _ = std::fs::create_dir_all(&dir);
    let mut overall: u64 = 0;
    let mut saved: Vec<Value> = Vec::new();
    for f in &files {
        let dest = unique_path(&dir, &sanitize_filename(&f.file_name));
        match download_file(
            &host, port, tls, &remote_session, &f.id, pin, &dest, &pair, state, &peer,
            &f.file_name, f.size, overall, total_size,
        ) {
            Ok(n) => {
                overall += n;
                saved.push(json!({
                    "path": dest.to_string_lossy(),
                    "fileName": f.file_name,
                    "fileType": f.file_type,
                    "size": n,
                }));
            }
            Err(e) => {
                state.sessions.lock().unwrap().remove(&remote_session);
                return Err(e);
            }
        }
    }
    state.sessions.lock().unwrap().remove(&remote_session);
    state.emit(json!({"type":"finished","direction":"receive","sessionId":remote_session,"peer":peer,"files":saved,"totalSize":total_size}));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn download_file(
    host: &str,
    port: u16,
    tls: bool,
    session: &str,
    file_id: &str,
    pin: Option<&str>,
    dest: &std::path::Path,
    pair: &Arc<(Mutex<Pending>, Condvar)>,
    state: &Arc<AppState>,
    peer: &str,
    file_name: &str,
    total: u64,
    already: u64,
    grand_total: u64,
) -> Result<u64, String> {
    let mut stream = crate::tls::connect(host, port, tls, Duration::from_secs(15))
        .map_err(|e| format!("Download connection failed: {}", e))?;
    let pin_q = pin
        .filter(|p| !p.is_empty())
        .map(|p| format!("&pin={}", http::percent_encode(p)))
        .unwrap_or_default();
    let path = format!(
        "/api/localsend/v2/download?sessionId={}&fileId={}{}",
        http::percent_encode(session),
        http::percent_encode(file_id),
        pin_q
    );
    let head = format!(
        "GET {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\nUser-Agent: RustySend/1.0\r\n\r\n",
        path, host, port
    );
    stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    let status: u16 = line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if status != 200 {
        return Err(format!("Download failed with HTTP {}", status));
    }
    let mut len: u64 = 0;
    loop {
        let mut h = String::new();
        reader.read_line(&mut h).map_err(|e| e.to_string())?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
    }

    let mut file = File::create(dest).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 64 * 1024];
    let mut written: u64 = 0;
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        written += n as u64;
        {
            let mut pend = pair.0.lock().unwrap();
            if pend.decision != Decision::Accepted {
                drop(pend);
                drop(file);
                let _ = std::fs::remove_file(dest);
                return Err("cancelled".into());
            }
            pend.last_activity = Instant::now();
        }
        if last_emit.elapsed() >= Duration::from_millis(100) {
            last_emit = Instant::now();
            state.emit(json!({
                "type": "progress",
                "direction": "receive",
                "sessionId": session,
                "fileId": file_id,
                "fileName": file_name,
                "transferred": written,
                "total": total,
                "overallTransferred": already + written,
                "overallTotal": grand_total,
                "peer": peer,
            }));
        }
    }
    let _ = file.flush();
    if len > 0 && written != len {
        let _ = std::fs::remove_file(dest);
        return Err("Incomplete download".into());
    }
    Ok(written)
}
