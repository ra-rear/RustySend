use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub const MAX_JSON_BODY: u64 = 32 * 1024 * 1024;

/// Anything that can act as a bidirectional byte stream (plain TCP or TLS).
pub trait ReadWrite: Read + Write {}
impl<T: Read + Write> ReadWrite for T {}

#[derive(Debug, Clone)]
pub struct RequestHead {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub version: String,
}

impl RequestHead {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(|s| s.as_str())
    }
    pub fn content_length(&self) -> Option<u64> {
        self.header("content-length").and_then(|v| v.trim().parse().ok())
    }
    pub fn is_chunked(&self) -> bool {
        self.header("transfer-encoding")
            .map(|v| v.to_ascii_lowercase().contains("chunked"))
            .unwrap_or(false)
    }
}

pub fn parse_query(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let mut it = pair.splitn(2, '=');
        let key = it.next().unwrap_or("");
        let value = it.next().unwrap_or("");
        map.insert(percent_decode(key), percent_decode(value));
    }
    map
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(hi), Some(lo)) = (hi, lo) {
                    out.push((hi * 16 + lo) as u8);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

pub fn read_head<R: BufRead>(reader: &mut R) -> std::io::Result<RequestHead> {
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if line.trim().is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "empty request"));
    }
    let mut parts = line.trim_end().split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/");
    let version = parts.next().unwrap_or("HTTP/1.1").to_string();
    let (path, query_raw) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q),
        None => (target.to_string(), ""),
    };
    let mut headers = HashMap::new();
    loop {
        let mut h = String::new();
        reader.read_line(&mut h)?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Ok(RequestHead {
        method,
        path,
        query: parse_query(query_raw),
        headers,
        version,
    })
}

/// Streaming body reader that understands Content-Length and chunked encoding.
pub struct BodyReader<'a, R: BufRead> {
    reader: &'a mut R,
    remaining: u64,
    chunked: bool,
    chunk_left: u64,
    done: bool,
}

impl<'a, R: BufRead> BodyReader<'a, R> {
    pub fn new(head: &RequestHead, reader: &'a mut R) -> Self {
        Self {
            reader,
            remaining: head.content_length().unwrap_or(0),
            chunked: head.is_chunked(),
            chunk_left: 0,
            done: false,
        }
    }

    fn read_chunk_header(&mut self) -> std::io::Result<()> {
        loop {
            let mut line = String::new();
            self.reader.read_line(&mut line)?;
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let size_part = line.split(';').next().unwrap_or("0");
            let size = u64::from_str_radix(size_part.trim(), 16).unwrap_or(0);
            if size == 0 {
                self.done = true;
            } else {
                self.chunk_left = size;
            }
            return Ok(());
        }
    }

    pub fn read_into(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.done {
            return Ok(0);
        }
        if self.chunked {
            if self.chunk_left == 0 {
                self.read_chunk_header()?;
                if self.done {
                    return Ok(0);
                }
            }
            let want = buf.len().min(self.chunk_left as usize);
            let n = self.reader.read(&mut buf[..want])?;
            self.chunk_left -= n as u64;
            if self.chunk_left == 0 {
                let mut crlf = [0u8; 2];
                let _ = self.reader.read_exact(&mut crlf);
            }
            Ok(n)
        } else {
            if self.remaining == 0 {
                return Ok(0);
            }
            let want = buf.len().min(self.remaining as usize);
            let n = self.reader.read(&mut buf[..want])?;
            self.remaining -= n as u64;
            Ok(n)
        }
    }

    pub fn read_all(&mut self, cap: u64) -> std::io::Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = self.read_into(&mut buf)?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
            if out.len() as u64 > cap {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "body too large",
                ));
            }
        }
        Ok(out)
    }
}

pub fn write_response(
    stream: &mut dyn Write,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "OK",
    };
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        reason,
        content_type,
        body.len()
    )
    .into_bytes();
    head.extend_from_slice(body);
    stream.write_all(&head)?;
    stream.flush()
}

pub fn write_json(stream: &mut dyn Write, status: u16, value: &serde_json::Value) {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let _ = write_response(stream, status, "application/json; charset=utf-8", &body);
}

pub fn write_empty(stream: &mut dyn Write, status: u16) {
    let _ = write_response(stream, status, "text/plain", b"");
}

// ---------------------------------------------------------------------------
// Minimal HTTP client
// ---------------------------------------------------------------------------

pub struct ClientResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

pub fn connect_tcp(host: &str, port: u16, timeout: Duration) -> std::io::Result<TcpStream> {
    use socket2::{Domain, Protocol, Socket, Type};
    let addr = (host, port)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no address"))?;
    let domain = if addr.is_ipv4() { Domain::IPV4 } else { Domain::IPV6 };
    let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    // On Android, cellular is often the default network. Binding to the local
    // address of the destination's subnet keeps LAN traffic on Wi-Fi.
    if let Some(local) = crate::util::local_ip_for(addr.ip()) {
        socket.bind(&std::net::SocketAddr::new(std::net::IpAddr::V4(local), 0).into())?;
    }
    socket.connect_timeout(&addr.into(), timeout)?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    socket.set_nodelay(true)?;
    // Larger kernel buffers help on high-latency Wi-Fi links.
    let _ = socket.set_send_buffer_size(512 * 1024);
    let _ = socket.set_recv_buffer_size(512 * 1024);
    Ok(socket.into())
}

pub fn read_client_response<R: BufRead>(reader: &mut R, max_body: usize) -> std::io::Result<ClientResponse> {
    let mut status_line = String::new();
    reader.read_line(&mut status_line)?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len.min(max_body)];
    if !body.is_empty() {
        reader.read_exact(&mut body)?;
    }
    Ok(ClientResponse { status, headers, body })
}

pub fn request_on(
    stream: &mut dyn ReadWrite,
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    content_type: Option<&str>,
    body: &[u8],
) -> std::io::Result<ClientResponse> {
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\nUser-Agent: LocalSend-Lite/1.0\r\n",
        method, path, host, port
    );
    if let Some(ct) = content_type {
        head.push_str(&format!("Content-Type: {}\r\n", ct));
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    let mut reader = BufReader::new(stream);
    read_client_response(&mut reader, 8 * 1024 * 1024)
}

pub fn request(
    host: &str,
    port: u16,
    tls: bool,
    method: &str,
    path: &str,
    content_type: Option<&str>,
    body: &[u8],
    timeout: Duration,
) -> std::io::Result<ClientResponse> {
    let mut stream = crate::tls::connect(host, port, tls, timeout)?;
    request_on(&mut *stream, host, port, method, path, content_type, body)
}

pub fn get_json(
    host: &str,
    port: u16,
    tls: bool,
    path: &str,
    timeout: Duration,
) -> Option<serde_json::Value> {
    let resp = request(host, port, tls, "GET", path, None, b"", timeout).ok()?;
    if resp.status != 200 {
        return None;
    }
    serde_json::from_slice(&resp.body).ok()
}

pub fn post_json(
    host: &str,
    port: u16,
    tls: bool,
    path: &str,
    value: &serde_json::Value,
    timeout: Duration,
) -> Option<ClientResponse> {
    let body = serde_json::to_vec(value).ok()?;
    request(host, port, tls, "POST", path, Some("application/json"), &body, timeout).ok()
}
