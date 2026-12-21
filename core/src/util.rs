use std::fs::File;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn random_hex(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    if let Ok(mut f) = File::open("/dev/urandom") {
        let _ = f.read_exact(&mut bytes);
    } else {
        let mut x = now_millis() ^ (std::process::id() as u64) << 32;
        for b in bytes.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x as u8;
        }
    }
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

pub fn sanitize_filename(name: &str) -> String {
    let trimmed = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    let base = if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "file"
    } else {
        trimmed
    };
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
    if cleaned.is_empty() {
        "file".to_string()
    } else {
        cleaned
    }
}

pub fn unique_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let mut candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = std::path::Path::new(name);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    for i in 1..10000 {
        let n = if ext.is_empty() {
            format!("{} ({})", stem, i)
        } else {
            format!("{} ({}).{}", stem, i, ext)
        };
        candidate = dir.join(n);
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{}-{}", random_hex(4), name))
}

pub fn local_ipv4_addresses() -> Vec<Ipv4Addr> {
    // Interface enumeration is a syscall-heavy operation that happens for every
    // outgoing connection; cache it briefly.
    static CACHE: OnceLock<Mutex<Option<(Instant, Vec<Ipv4Addr>)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((at, ips)) = guard.as_ref() {
            if at.elapsed() < Duration::from_secs(5) {
                return ips.clone();
            }
        }
    }
    let ips = enumerate_local_ipv4();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), ips.clone()));
    }
    ips
}

fn enumerate_local_ipv4() -> Vec<Ipv4Addr> {
    let mut wifi: Vec<Ipv4Addr> = Vec::new();
    let mut others: Vec<Ipv4Addr> = Vec::new();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            let ip = iface.addr.ip();
            if let IpAddr::V4(v4) = ip {
                if v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() {
                    continue;
                }
                let name = iface.name.to_ascii_lowercase();
                if name.contains("wlan") || name.contains("wifi") || name.contains("ap") || name.contains("softap") {
                    if !wifi.contains(&v4) {
                        wifi.push(v4);
                    }
                } else if !others.contains(&v4) {
                    others.push(v4);
                }
            }
        }
    }
    wifi.extend(others);
    if wifi.is_empty() {
        wifi.push(Ipv4Addr::LOCALHOST);
    }
    wifi
}

/// The local IPv4 address that shares a /24 with the destination, if any.
/// Used to force LAN traffic out of the Wi-Fi interface when cellular is the
/// default network on Android.
pub fn local_ip_for(dest: IpAddr) -> Option<Ipv4Addr> {
    if let IpAddr::V4(dest4) = dest {
        let d = dest4.octets();
        for ip in local_ipv4_addresses() {
            let o = ip.octets();
            if o[0] == d[0] && o[1] == d[1] && o[2] == d[2] {
                return Some(ip);
            }
        }
    }
    None
}

/// /24 broadcast address for an IPv4 host (LocalSend assumes a /24 LAN).
pub fn subnet_broadcast(ip: Ipv4Addr) -> Ipv4Addr {
    let o = ip.octets();
    Ipv4Addr::new(o[0], o[1], o[2], 255)
}

/// The /24 network prefix for an IPv4 host.
pub fn subnet_prefix(ip: Ipv4Addr) -> (u8, u8, u8) {
    let o = ip.octets();
    (o[0], o[1], o[2])
}

pub fn mime_from_name(name: &str) -> &'static str {
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "txt" | "md" | "log" => "text/plain",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "apk" => "application/vnd.android.package-archive",
        "zip" => "application/zip",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "rs" => "text/rust",
        _ => "application/octet-stream",
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1000.0 && unit < UNITS.len() - 1 {
        size /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{:.1} {}", size, UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_blocks_traversal() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("a/b/../c.txt"), "c.txt");
        assert_eq!(sanitize_filename(".."), "file");
        assert_eq!(sanitize_filename(""), "file");
        assert_eq!(sanitize_filename("normal file.jpg"), "normal file.jpg");
    }
}
