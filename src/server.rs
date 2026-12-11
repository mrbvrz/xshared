use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, RwLock,
};
use std::task::{Context, Poll};
use std::time::{Instant, UNIX_EPOCH};

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Query, State},
    http::{header, HeaderMap, Method, StatusCode, Uri},
    response::{Html, IntoResponse, Json, Response},
    routing::{any, delete, get, post, put},
    Router,
};
use axum::extract::Path as AxumPath;
use chrono::Local;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, ReadBuf};
use tokio::sync::{broadcast, oneshot};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

const INDEX_HTML: &str = include_str!("../assets/index.html");
const UNCUT_WOFF2: &[u8] = include_bytes!("../assets/fonts/UncutSans-Variable.woff2");
const APP_ICON_SVG: &str = include_str!("../assets/icons/app-icon.svg");
const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icons/app-icon.png");

pub const MAX_CLIPBOARD_BYTES: usize = 256 * 1024;
/// Newest-first entries kept for the LAN clipboard feed.
pub const MAX_CLIPBOARD_HISTORY: usize = 100;
pub const DISK_SAFETY_MARGIN_BYTES: u64 = 16 * 1024 * 1024;

/// Bounds for the in-memory `/api/thumb` cache. Thumbnails are small, so the
/// byte cap is the real limit and the item cap only guards tiny entries.
const THUMB_CACHE_MAX_BYTES: usize = 48 * 1024 * 1024;
const THUMB_CACHE_MAX_ITEMS: usize = 512;
/// Longest edge of a generated image thumbnail, enough for a 2x tile.
const THUMB_MAX_EDGE: u32 = 480;

/// Least-recently-used byte cache keyed by path plus file stamp.
#[derive(Default)]
pub struct ThumbCache {
    entries: HashMap<String, (Vec<u8>, &'static str)>,
    order: std::collections::VecDeque<String>,
    total: usize,
}

impl ThumbCache {
    fn get(&mut self, key: &str) -> Option<(Vec<u8>, &'static str)> {
        let (bytes, mime) = self.entries.get(key)?;
        let hit = (bytes.clone(), *mime);
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            let k = self.order.remove(pos).unwrap_or_default();
            self.order.push_back(k);
        }
        Some(hit)
    }

    fn insert(&mut self, key: String, bytes: Vec<u8>, mime: &'static str) {
        if let Some((old, _)) = self.entries.remove(&key) {
            self.total = self.total.saturating_sub(old.len());
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
        }
        self.total += bytes.len();
        self.entries.insert(key.clone(), (bytes, mime));
        self.order.push_back(key);
        while self.total > THUMB_CACHE_MAX_BYTES || self.order.len() > THUMB_CACHE_MAX_ITEMS {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((old, _)) = self.entries.remove(&oldest) {
                self.total = self.total.saturating_sub(old.len());
            }
        }
    }
}

/// Cap for one resumable upload request, well below the 20 GB body limit so a
/// single request cannot pin an arbitrary amount of memory.
pub const MAX_UPLOAD_CHUNK_BYTES: usize = 64 * 1024 * 1024;
/// Partial uploads untouched for a day are deleted on the next request.
pub const UPLOAD_SESSION_MAX_AGE: std::time::Duration =
    std::time::Duration::from_secs(24 * 60 * 60);

/// Chunked uploads park their bytes next to the destination in a hidden
/// `.xshared-upload-<id>.part` file so the final rename never crosses a
/// filesystem. Listings skip these names.
pub fn is_upload_partial(name: &str) -> bool {
    name.starts_with(".xshared-upload-")
        && name.ends_with(".part")
        && !name.contains('/')
        && !name.contains('\\')
}

/// Per-mount folder holding soft-deleted items when trash is enabled.
pub const TRASH_DIR: &str = ".xshared-trash";

/// Server-owned names that listings, WebDAV, DLNA and search must never expose.
pub fn is_reserved_entry(name: &str) -> bool {
    name == TRASH_DIR || is_upload_partial(name)
}

/// Page policy for the SPA and every JSON/API response. The app ships inline
/// styles and one inline script, so those two need 'unsafe-inline'; everything
/// else stays same-origin (plus data:/blob: for thumbnails and media previews).
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; font-src 'self' data:; connect-src 'self'; object-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'self'";

/// Login brute-force guard: attempts allowed inside the window before lockout.
pub const LOGIN_MAX_FAILURES: usize = 5;
pub const LOGIN_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_string()
}

pub fn available_disk_bytes(path: &Path) -> Option<u64> {
    let mut probe = path;
    while !probe.exists() {
        if let Some(parent) = probe.parent() {
            if parent.as_os_str().is_empty() {
                break;
            }
            probe = parent;
        } else {
            break;
        }
    }

    #[cfg(unix)]
    {
        #[cfg(target_os = "macos")]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt;

            #[repr(C)]
            struct StatVfs {
                f_bsize: std::ffi::c_ulong,
                f_frsize: std::ffi::c_ulong,
                f_blocks: std::ffi::c_uint,
                f_bfree: std::ffi::c_uint,
                f_bavail: std::ffi::c_uint,
                f_files: std::ffi::c_uint,
                f_ffree: std::ffi::c_uint,
                f_favail: std::ffi::c_uint,
                f_fsid: std::ffi::c_ulong,
                f_flag: std::ffi::c_ulong,
                f_namemax: std::ffi::c_ulong,
            }

            extern "C" {
                fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> std::ffi::c_int;
            }

            if let Ok(c_path) = CString::new(probe.as_os_str().as_bytes()) {
                let mut buf = unsafe { std::mem::zeroed::<StatVfs>() };
                let rc = unsafe { statvfs(c_path.as_ptr(), &mut buf) };
                if rc == 0 {
                    let unit = if buf.f_frsize > 0 {
                        buf.f_frsize as u64
                    } else {
                        buf.f_bsize as u64
                    };
                    if unit > 0 {
                        return Some((buf.f_bavail as u64).saturating_mul(unit));
                    }
                }
            }
        }

        #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt;

            #[repr(C)]
            struct StatVfs {
                f_bsize: std::ffi::c_ulong,
                f_frsize: std::ffi::c_ulong,
                f_blocks: u64,
                f_bfree: u64,
                f_bavail: u64,
                f_files: u64,
                f_ffree: u64,
                f_favail: u64,
                f_fsid: std::ffi::c_ulong,
                f_flag: std::ffi::c_ulong,
                f_namemax: std::ffi::c_ulong,
                __f_spare: [std::ffi::c_int; 6],
            }

            extern "C" {
                fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> std::ffi::c_int;
            }

            if let Ok(c_path) = CString::new(probe.as_os_str().as_bytes()) {
                let mut buf = unsafe { std::mem::zeroed::<StatVfs>() };
                let rc = unsafe { statvfs(c_path.as_ptr(), &mut buf) };
                if rc == 0 {
                    let unit = if buf.f_frsize > 0 {
                        buf.f_frsize as u64
                    } else {
                        buf.f_bsize as u64
                    };
                    if unit > 0 {
                        return Some(buf.f_bavail.saturating_mul(unit));
                    }
                }
            }
        }

        let output = std::process::Command::new("df")
            .arg("-Pk")
            .arg(probe)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let data_line = stdout.lines().nth(1)?;
        let avail_kb: u64 = data_line.split_whitespace().nth(3)?.parse().ok()?;
        Some(avail_kb.saturating_mul(1024))
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        extern "system" {
            fn GetDiskFreeSpaceExW(
                lp_directory_name: *const u16,
                lp_free_bytes_available_to_caller: *mut u64,
                lp_total_number_of_bytes: *mut u64,
                lp_total_number_of_free_bytes: *mut u64,
            ) -> i32;
        }

        let mut wide: Vec<u16> = probe.as_os_str().encode_wide().collect();
        wide.push(0);
        let mut free_avail: u64 = 0;
        let mut total_bytes: u64 = 0;
        let mut total_free: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_avail,
                &mut total_bytes,
                &mut total_free,
            )
        };
        if ok != 0 {
            Some(free_avail)
        } else {
            None
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = probe;
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccessMode {
    ReadWrite,
    ReadOnly,
    DropBox,
}

impl Default for AccessMode {
    fn default() -> Self {
        Self::ReadWrite
    }
}

impl AccessMode {
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::ReadWrite => "read_write",
            Self::ReadOnly => "read_only",
            Self::DropBox => "drop_box",
        }
    }

    pub fn from_code(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "read_only" | "read-only" | "readonly" => Self::ReadOnly,
            "drop_box" | "drop-box" | "dropbox" | "upload_only" | "upload-only" => Self::DropBox,
            _ => Self::ReadWrite,
        }
    }
}

/// What the server does when an upload would overwrite an existing name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UploadConflict {
    /// Add a `-1`, `-2` suffix and keep both files.
    #[default]
    Rename,
    /// Replace the existing file.
    Overwrite,
    /// Leave the existing file and drop the upload.
    Skip,
}

impl UploadConflict {
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::Rename => "rename",
            Self::Overwrite => "overwrite",
            Self::Skip => "skip",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "rename" | "auto_rename" | "auto-rename" | "auto" => Some(Self::Rename),
            "overwrite" | "replace" => Some(Self::Overwrite),
            "skip" | "keep" => Some(Self::Skip),
            _ => None,
        }
    }
}

/// One shared directory mounted as a top-level virtual folder on the board.
/// `name` is the client-visible folder name and must stay unique.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualMount {
    pub name: String,
    pub path: PathBuf,
}

impl VirtualMount {
    /// Builds the mount list, deriving a unique folder name from each path.
    pub fn from_paths(paths: &[PathBuf]) -> Vec<VirtualMount> {
        let mut mounts: Vec<VirtualMount> = Vec::new();
        for path in paths {
            let base = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| "Shared".to_string());
            let mut name = base.clone();
            let mut suffix = 2usize;
            while mounts.iter().any(|m| m.name.eq_ignore_ascii_case(&name)) {
                name = format!("{} ({})", base, suffix);
                suffix += 1;
            }
            mounts.push(VirtualMount {
                name,
                path: path.clone(),
            });
        }
        mounts
    }
}

#[derive(Clone)]
pub struct ServerConfig {
    pub mounts: Vec<VirtualMount>,
    pub port: u16,
    pub bind_ip: Option<String>,
    pub password: Option<String>,
    pub access_mode: AccessMode,
    pub allow_delete: bool,
    /// Move deleted items into `.xshared-trash` instead of unlinking them.
    pub trash_enabled: bool,
    /// Host default for upload filename clashes.
    pub upload_conflict: UploadConflict,
    pub speed_limit_kbps: u64,
    pub dlna_enabled: bool,
    pub dlna_port: u16,
}

impl ServerConfig {
    /// First mount, used for disk space and any single-root summary value.
    pub fn primary_root(&self) -> PathBuf {
        self.mounts
            .first()
            .map(|m| m.path.clone())
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkInterfaceInfo {
    pub name: String,
    pub ip: String,
    pub kind: String,
    pub kind_label: String,
}

/// Machine readable adapter class, one of `wifi`, `ethernet`, `vpn`, `hotspot`, `lan`.
pub fn classify_interface_kind_code(name: &str, ip: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if ip.starts_with("100.")
        || lower.contains("tailscale")
        || lower.contains("utun")
        || lower.starts_with("ppp")
        || lower.starts_with("tun")
        || lower.starts_with("tap")
        || lower.contains("zt")
        || lower.contains("zerotier")
        || lower.contains("wg")
        || lower.contains("wireguard")
    {
        "vpn"
    } else if lower.starts_with("wl")
        || lower.contains("wi-fi")
        || lower.contains("wifi")
        || lower == "en0"
    {
        "wifi"
    } else if lower.starts_with("en") || lower.starts_with("eth") {
        "ethernet"
    } else if lower.contains("bridge")
        || lower.contains("ap")
        || lower.starts_with("docker")
        || lower.starts_with("veth")
    {
        "hotspot"
    } else {
        "lan"
    }
}

fn classify_interface_kind(name: &str, ip: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if ip.starts_with("100.")
        || lower.contains("tailscale")
        || lower.contains("utun")
        || lower.starts_with("ppp")
        || lower.starts_with("tun")
        || lower.starts_with("tap")
    {
        "VPN".to_string()
    } else if lower.contains("zt") || lower.contains("zerotier") {
        "ZeroTier".to_string()
    } else if lower.contains("wg") || lower.contains("wireguard") {
        "WireGuard".to_string()
    } else if lower.starts_with("wl")
        || lower.contains("wi-fi")
        || lower.contains("wifi")
        || lower == "en0"
    {
        "Wi-Fi / LAN".to_string()
    } else if lower.starts_with("en") || lower.starts_with("eth") {
        "Ethernet / LAN".to_string()
    } else if lower.contains("bridge") || lower.contains("ap") || lower.starts_with("docker") || lower.starts_with("veth") {
        "Hotspot / Bridge".to_string()
    } else {
        "LAN".to_string()
    }
}

fn interface_lan_priority(iface: &NetworkInterfaceInfo) -> u8 {
    let lower = iface.name.to_ascii_lowercase();
    if lower.starts_with("ppp")
        || lower.starts_with("utun")
        || lower.starts_with("tun")
        || lower.starts_with("tap")
        || lower.contains("tailscale")
        || lower.contains("wg")
        || lower.contains("zt")
        || iface.ip.starts_with("100.")
    {
        3
    } else if lower.contains("bridge") || lower.starts_with("docker") || lower.starts_with("veth") {
        2
    } else if lower == "en0"
        || lower.starts_with("en")
        || lower.starts_with("eth")
        || lower.starts_with("wl")
        || lower.contains("wi-fi")
        || lower.contains("wifi")
    {
        0
    } else {
        1
    }
}

pub fn list_network_interfaces() -> Vec<NetworkInterfaceInfo> {
    let mut out = Vec::new();
    let mut seen_ips = HashSet::new();

    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if iface.is_loopback() {
                continue;
            }
            if let IpAddr::V4(ipv4) = iface.ip() {
                let octets = ipv4.octets();
                if octets[0] == 169 && octets[1] == 254 {
                    continue;
                }
                let ip_str = ipv4.to_string();
                if seen_ips.insert(ip_str.clone()) {
                    let kind_label = classify_interface_kind(&iface.name, &ip_str);
                    let kind = classify_interface_kind_code(&iface.name, &ip_str);
                    out.push(NetworkInterfaceInfo {
                        name: iface.name,
                        ip: ip_str,
                        kind: kind.to_string(),
                        kind_label,
                    });
                }
            }
        }
    }

    let primary = detect_lan_ip();
    if primary != "127.0.0.1" && seen_ips.insert(primary.clone()) {
        out.insert(
            0,
            NetworkInterfaceInfo {
                name: "Primary".to_string(),
                ip: primary,
                kind: "lan".to_string(),
                kind_label: "Wi-Fi / LAN".to_string(),
            },
        );
    }

    out.sort_by(|a, b| {
        interface_lan_priority(a)
            .cmp(&interface_lan_priority(b))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

pub fn resolve_advertised_ip(preferred: Option<&str>) -> String {
    let interfaces = list_network_interfaces();
    if let Some(pref) = preferred {
        let trimmed = pref.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
            if interfaces.iter().any(|i| i.ip == trimmed) {
                return trimmed.to_string();
            }
        }
    }
    if let Some(best_lan) = interfaces.iter().find(|i| interface_lan_priority(i) <= 1) {
        return best_lan.ip.clone();
    }
    detect_lan_ip()
}

#[derive(Clone, Debug)]
pub struct AccessLogEntry {
    pub timestamp: String,
    pub action: String,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ConnectedClientDto {
    pub client_id: String,
    pub ip: String,
    pub device_label: String,
    pub os_kind: OsKind,
    pub browser_kind: BrowserKind,
    pub connected_at: String,
    pub last_seen_at: String,
    pub uploaded_bytes: u64,
    pub downloaded_bytes: u64,
    pub sse_active: bool,
    pub blocked: bool,
}

#[derive(Clone, Debug)]
pub struct ClientRecord {
    pub client_id: String,
    pub ip: String,
    pub device_label: String,
    pub os_kind: OsKind,
    pub browser_kind: BrowserKind,
    pub connected_at: String,
    pub last_seen_at: String,
    pub uploaded_bytes: u64,
    pub downloaded_bytes: u64,
    pub sse_connections: u32,
    pub session_tokens: HashSet<String>,
    pub blocked: bool,
}

impl ClientRecord {
    pub fn to_dto(&self) -> ConnectedClientDto {
        ConnectedClientDto {
            client_id: self.client_id.clone(),
            ip: self.ip.clone(),
            device_label: self.device_label.clone(),
            os_kind: self.os_kind,
            browser_kind: self.browser_kind,
            connected_at: self.connected_at.clone(),
            last_seen_at: self.last_seen_at.clone(),
            uploaded_bytes: self.uploaded_bytes,
            downloaded_bytes: self.downloaded_bytes,
            sse_active: self.sse_connections > 0,
            blocked: self.blocked,
        }
    }
}

/// Structured operating system family parsed from a User-Agent string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OsKind {
    Macos,
    Ios,
    Ipados,
    Windows,
    Android,
    Linux,
    Unknown,
}

/// Structured browser family parsed from a User-Agent string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserKind {
    Safari,
    Chrome,
    Firefox,
    Edge,
    Opera,
    Cli,
    Browser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserAgentMeta {
    pub os_kind: OsKind,
    pub browser_kind: BrowserKind,
    pub os_label: &'static str,
    pub browser_label: &'static str,
}

fn cli_tool_label(lower: &str) -> Option<&'static str> {
    if lower.starts_with("curl/") {
        Some("curl")
    } else if lower.starts_with("wget/") {
        Some("wget")
    } else if lower.starts_with("httpie/") || lower.contains("httpie") {
        Some("HTTPie")
    } else {
        None
    }
}

/// Detect OS and browser families from a raw User-Agent string.
///
/// Detection order matters: iPhone/iPad user agents also contain `Mac OS X`,
/// Chromium based browsers also contain `Safari`, and Android user agents also
/// contain `Linux`, so the more specific token must be checked first.
pub fn parse_user_agent_meta(ua: &str) -> UserAgentMeta {
    let lower = ua.trim().to_ascii_lowercase();

    let (os_kind, os_label) = if lower.contains("ipad") {
        (OsKind::Ipados, "iPad")
    } else if lower.contains("iphone") || lower.contains("ipod") {
        (OsKind::Ios, "iPhone")
    } else if lower.contains("android") {
        (OsKind::Android, "Android")
    } else if lower.contains("windows") {
        (OsKind::Windows, "Windows")
    } else if lower.contains("macintosh") || lower.contains("mac os x") {
        (OsKind::Macos, "macOS")
    } else if lower.contains("cros") {
        (OsKind::Linux, "ChromeOS")
    } else if lower.contains("linux") {
        (OsKind::Linux, "Linux")
    } else {
        (OsKind::Unknown, "Device")
    };

    let (browser_kind, browser_label) = if let Some(tool) = cli_tool_label(&lower) {
        (BrowserKind::Cli, tool)
    } else if lower.contains("edg/") || lower.contains("edga/") || lower.contains("edgios/") {
        (BrowserKind::Edge, "Edge")
    } else if lower.contains("opr/") || lower.contains("opera") {
        (BrowserKind::Opera, "Opera")
    } else if lower.contains("brave") {
        (BrowserKind::Chrome, "Brave")
    } else if lower.contains("firefox/") || lower.contains("fxios/") {
        (BrowserKind::Firefox, "Firefox")
    } else if lower.contains("crios/")
        || (lower.contains("chrome/") && !lower.contains("chromium"))
    {
        (BrowserKind::Chrome, "Chrome")
    } else if lower.contains("safari/") {
        (BrowserKind::Safari, "Safari")
    } else {
        (BrowserKind::Browser, "Browser")
    };

    UserAgentMeta {
        os_kind,
        browser_kind,
        os_label,
        browser_label,
    }
}

pub fn parse_user_agent_label(ua: &str) -> String {
    let meta = parse_user_agent_meta(ua);
    if meta.browser_kind == BrowserKind::Cli {
        return format!("CLI · {}", meta.browser_label);
    }
    if ua.trim().is_empty() {
        return "Browser Client".to_string();
    }
    format!("{} · {}", meta.os_label, meta.browser_label)
}

pub fn extract_client_ip(headers: &HeaderMap) -> String {
    if let Some(cf_ip) = headers.get("cf-connecting-ip").and_then(|v| v.to_str().ok()) {
        let t = cf_ip.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(first) = xff.split(',').next() {
            let t = first.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    if let Some(peer) = headers
        .get("x-xshared-peer-ip")
        .and_then(|v| v.to_str().ok())
    {
        let t = peer.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    "127.0.0.1".to_string()
}

pub fn extract_user_agent(headers: &HeaderMap) -> String {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

#[derive(Clone, Default, Serialize)]
pub struct TrafficSnapshot {
    pub up_kbps: f64,
    pub down_kbps: f64,
    pub total_up_bytes: u64,
    pub total_down_bytes: u64,
    pub speed_limit_kbps: u64,
    pub free_disk_bytes: Option<u64>,
    pub connected_visitors: u64,
    pub tunnel_url: Option<String>,
    pub lan_url: String,
    pub mdns_url: String,
    pub access_mode: String,
}

pub const SHARE_MAX_ACTIVE: usize = 256;

/// Scope kind of a capability share link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareKind {
    File,
    Folder,
}

impl ShareKind {
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
        }
    }

    pub fn from_code(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "file" => Some(Self::File),
            "folder" | "dir" | "directory" => Some(Self::Folder),
            _ => None,
        }
    }
}

/// Expiry choice accepted by `POST /api/share`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareExpiry {
    Minutes15,
    Hour1,
    Hours24,
    UntilStop,
}

impl ShareExpiry {
    pub fn from_code(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "15m" | "15" | "15_minutes" | "minutes_15" => Some(Self::Minutes15),
            "1h" | "1_hour" | "hour_1" | "60m" => Some(Self::Hour1),
            "24h" | "24_hours" | "hours_24" | "1d" => Some(Self::Hours24),
            "until_stop" | "until_stopped" | "never" | "none" | "server_stop" => {
                Some(Self::UntilStop)
            }
            _ => None,
        }
    }

    pub fn as_code(&self) -> &'static str {
        match self {
            Self::Minutes15 => "15m",
            Self::Hour1 => "1h",
            Self::Hours24 => "24h",
            Self::UntilStop => "until_stop",
        }
    }

    pub fn ttl(&self) -> Option<std::time::Duration> {
        match self {
            Self::Minutes15 => Some(std::time::Duration::from_secs(15 * 60)),
            Self::Hour1 => Some(std::time::Duration::from_secs(60 * 60)),
            Self::Hours24 => Some(std::time::Duration::from_secs(24 * 60 * 60)),
            Self::UntilStop => None,
        }
    }
}

/// In-memory capability link for a single file or folder.
#[derive(Clone, Debug)]
pub struct ShareLink {
    pub token: String,
    pub rel_path: String,
    pub name: String,
    pub kind: ShareKind,
    pub expiry_code: String,
    pub expires_at: Option<Instant>,
    pub max_downloads: Option<u64>,
    pub download_count: u64,
    pub view_count: u64,
    pub bypass_password: bool,
    pub created_at: Instant,
    pub created_at_label: String,
}

impl ShareLink {
    pub fn is_expired_at(&self, now: Instant) -> bool {
        self.expires_at.map(|deadline| now >= deadline).unwrap_or(false)
    }

    pub fn is_exhausted(&self) -> bool {
        self.max_downloads
            .map(|limit| limit > 0 && self.download_count >= limit)
            .unwrap_or(false)
    }

    pub fn is_active_at(&self, now: Instant) -> bool {
        !self.is_expired_at(now) && !self.is_exhausted()
    }

    pub fn remaining_secs_at(&self, now: Instant) -> Option<u64> {
        self.expires_at.map(|deadline| {
            deadline
                .checked_duration_since(now)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        })
    }

    pub fn remaining_downloads(&self) -> Option<u64> {
        self.max_downloads
            .map(|limit| limit.saturating_sub(self.download_count))
    }
}

/// Result of looking a share token up for one request.
#[derive(Clone, Debug)]
pub enum ShareAccess {
    Active(Box<ShareLink>),
    Expired,
    Exhausted,
    NotFound,
}

#[derive(Clone, Debug, Serialize)]
pub struct ShareLinkDto {
    pub token: String,
    pub url_path: String,
    pub name: String,
    pub rel_path: String,
    pub kind: String,
    pub expiry: String,
    pub created_at: String,
    pub expires_in_secs: Option<u64>,
    pub max_downloads: Option<u64>,
    pub download_count: u64,
    pub remaining_downloads: Option<u64>,
    pub view_count: u64,
    pub bypass_password: bool,
    pub status: String,
}

fn random_share_token() -> String {
    // 32 hex chars from two v4 UUIDs keep the token unguessable without new deps.
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// One resumable upload. The client owns the id, so re-sending the same id
/// resumes from `received` instead of starting over.
pub struct UploadSession {
    partial_path: PathBuf,
    dest_dir: PathBuf,
    file_name: String,
    conflict: UploadConflict,
    size: u64,
    rel_dir: String,
    received: AtomicU64,
    last_activity: std::sync::Mutex<Instant>,
    lock: tokio::sync::Mutex<()>,
}

pub struct SharedServerState {
    pub config: RwLock<ServerConfig>,
    pub sessions: RwLock<HashSet<String>>,
    pub upload_sessions: RwLock<HashMap<String, Arc<UploadSession>>>,
    pub clients: RwLock<HashMap<String, ClientRecord>>,
    pub blocked_ips: RwLock<HashSet<String>>,
    pub login_failures: RwLock<HashMap<String, (usize, Instant)>>,
    pub logs: RwLock<Vec<AccessLogEntry>>,
    pub shares: RwLock<HashMap<String, ShareLink>>,
    pub clipboard_text: RwLock<(String, String)>,
    pub clipboard_history: RwLock<Vec<ClipboardEntry>>,
    pub tunnel_url: RwLock<Option<String>>,
    pub tunnel_status: RwLock<Option<String>>,
    pub root_ca_pem: RwLock<String>,
    pub root_ca_der: RwLock<Vec<u8>>,
    pub total_uploaded_bytes: AtomicU64,
    pub total_downloaded_bytes: AtomicU64,
    pub speed_limit_kbps: AtomicU64,
    pub active_visitors: AtomicU64,
    pub event_tx: broadcast::Sender<String>,
    pub traffic_sampler: RwLock<(Instant, u64, u64, TrafficSnapshot)>,
    pub thumb_cache: std::sync::Mutex<ThumbCache>,
}

impl SharedServerState {
    pub fn new(config: ServerConfig) -> Arc<Self> {
        let initial_limit = config.speed_limit_kbps;
        let initial_free = available_disk_bytes(&config.primary_root());
        let active_ip = resolve_advertised_ip(config.bind_ip.as_deref());
        let initial_lan = format!("https://{}:{}", active_ip, config.port);
        let initial_mdns = format!("https://xshared.local:{}", config.port);
        let initial_mode = config.access_mode.as_code().to_string();
        let (event_tx, _) = broadcast::channel(128);
        Arc::new(Self {
            config: RwLock::new(config),
            sessions: RwLock::new(HashSet::new()),
            upload_sessions: RwLock::new(HashMap::new()),
            clients: RwLock::new(HashMap::new()),
            blocked_ips: RwLock::new(HashSet::new()),
            login_failures: RwLock::new(HashMap::new()),
            logs: RwLock::new(Vec::new()),
            shares: RwLock::new(HashMap::new()),
            clipboard_text: RwLock::new((String::new(), String::new())),
            clipboard_history: RwLock::new(Vec::new()),
            tunnel_url: RwLock::new(None),
            tunnel_status: RwLock::new(None),
            root_ca_pem: RwLock::new(String::new()),
            root_ca_der: RwLock::new(Vec::new()),
            total_uploaded_bytes: AtomicU64::new(0),
            total_downloaded_bytes: AtomicU64::new(0),
            speed_limit_kbps: AtomicU64::new(initial_limit),
            active_visitors: AtomicU64::new(0),
            event_tx,
            traffic_sampler: RwLock::new((
                Instant::now(),
                0,
                0,
                TrafficSnapshot {
                    speed_limit_kbps: initial_limit,
                    free_disk_bytes: initial_free,
                    lan_url: initial_lan,
                    mdns_url: initial_mdns,
                    access_mode: initial_mode,
                    ..TrafficSnapshot::default()
                },
            )),
            thumb_cache: std::sync::Mutex::new(ThumbCache::default()),
        })
    }

    pub fn advertised_ip(&self) -> String {
        let bind_pref = self
            .config
            .read()
            .ok()
            .and_then(|c| c.bind_ip.clone());
        resolve_advertised_ip(bind_pref.as_deref())
    }

    pub fn is_ip_blocked(&self, ip: &str) -> bool {
        self.blocked_ips
            .read()
            .map(|set| set.contains(ip))
            .unwrap_or(false)
    }

    /// Seconds left before `ip` may try the password again, or None when not locked out.
    pub fn login_retry_after(&self, ip: &str, now: Instant) -> Option<u64> {
        let map = self.login_failures.read().ok()?;
        let (count, first) = *map.get(ip)?;
        if count < LOGIN_MAX_FAILURES {
            return None;
        }
        let remaining = LOGIN_WINDOW.checked_sub(now.saturating_duration_since(first))?;
        if remaining.is_zero() {
            return None;
        }
        Some(remaining.as_secs().max(1))
    }

    /// Record one failed password attempt and return the failure count in the window.
    pub fn record_login_failure(&self, ip: &str, now: Instant) -> usize {
        let Ok(mut map) = self.login_failures.write() else {
            return 0;
        };
        if map.len() > 1024 {
            map.retain(|_, (_, first)| now.saturating_duration_since(*first) < LOGIN_WINDOW);
        }
        let entry = map.entry(ip.to_string()).or_insert((0, now));
        if now.saturating_duration_since(entry.1) >= LOGIN_WINDOW {
            *entry = (0, now);
        }
        entry.0 += 1;
        entry.0
    }

    pub fn clear_login_failures(&self, ip: &str) {
        if let Ok(mut map) = self.login_failures.write() {
            map.remove(ip);
        }
    }

    pub fn touch_client(
        &self,
        ip: &str,
        ua: &str,
        session_token: Option<&str>,
        sse_delta: i32,
    ) -> String {
        let device_label = parse_user_agent_label(ua);
        let ua_meta = parse_user_agent_meta(ua);
        let client_id = format!("{}|{}", ip, device_label);
        let now_str = Local::now().format("%H:%M:%S").to_string();
        let is_blocked = self.is_ip_blocked(ip);

        if let Ok(mut map) = self.clients.write() {
            let entry = map.entry(client_id.clone()).or_insert_with(|| ClientRecord {
                client_id: client_id.clone(),
                ip: ip.to_string(),
                device_label: device_label.clone(),
                os_kind: ua_meta.os_kind,
                browser_kind: ua_meta.browser_kind,
                connected_at: now_str.clone(),
                last_seen_at: now_str.clone(),
                uploaded_bytes: 0,
                downloaded_bytes: 0,
                sse_connections: 0,
                session_tokens: HashSet::new(),
                blocked: is_blocked,
            });
            entry.last_seen_at = now_str;
            entry.blocked = is_blocked;
            entry.os_kind = ua_meta.os_kind;
            entry.browser_kind = ua_meta.browser_kind;
            if let Some(tok) = session_token {
                if !tok.is_empty() {
                    entry.session_tokens.insert(tok.to_string());
                }
            }
            if sse_delta > 0 {
                entry.sse_connections = entry.sse_connections.saturating_add(sse_delta as u32);
            } else if sse_delta < 0 {
                entry.sse_connections =
                    entry.sse_connections.saturating_sub((-sse_delta) as u32);
            }
        }
        client_id
    }

    pub fn add_client_uploaded_bytes(&self, client_id: &str, bytes: u64) {
        if bytes == 0 || client_id.is_empty() {
            return;
        }
        if let Ok(mut map) = self.clients.write() {
            if let Some(rec) = map.get_mut(client_id) {
                rec.uploaded_bytes = rec.uploaded_bytes.saturating_add(bytes);
                rec.last_seen_at = Local::now().format("%H:%M:%S").to_string();
            }
        }
    }

    pub fn add_client_downloaded_bytes(&self, client_id: &str, bytes: u64) {
        if bytes == 0 || client_id.is_empty() {
            return;
        }
        if let Ok(mut map) = self.clients.write() {
            if let Some(rec) = map.get_mut(client_id) {
                rec.downloaded_bytes = rec.downloaded_bytes.saturating_add(bytes);
                rec.last_seen_at = Local::now().format("%H:%M:%S").to_string();
            }
        }
    }

    pub fn snapshot_clients(&self) -> Vec<ConnectedClientDto> {
        let mut list: Vec<ConnectedClientDto> = self
            .clients
            .read()
            .map(|map| map.values().map(|c| c.to_dto()).collect())
            .unwrap_or_default();
        list.sort_by(|a, b| {
            b.sse_active
                .cmp(&a.sse_active)
                .then_with(|| a.blocked.cmp(&b.blocked))
                .then_with(|| b.last_seen_at.cmp(&a.last_seen_at))
        });
        list
    }

    pub fn revoke_client(&self, client_id: &str, block_ip: bool) -> bool {
        let mut target_ip = None;
        let mut tokens_to_remove = Vec::new();
        let mut device_desc = String::new();

        if let Ok(mut map) = self.clients.write() {
            if let Some(rec) = map.get_mut(client_id) {
                target_ip = Some(rec.ip.clone());
                device_desc = format!("{} ({})", rec.device_label, rec.ip);
                tokens_to_remove.extend(rec.session_tokens.drain());
                if block_ip {
                    rec.blocked = true;
                }
            }
            if !block_ip {
                map.remove(client_id);
            }
        }

        if let Some(ref ip) = target_ip {
            if !tokens_to_remove.is_empty() {
                if let Ok(mut sessions) = self.sessions.write() {
                    for tok in &tokens_to_remove {
                        sessions.remove(tok);
                    }
                }
            }
            if block_ip {
                if let Ok(mut blocked) = self.blocked_ips.write() {
                    blocked.insert(ip.clone());
                }
                if let Ok(mut map) = self.clients.write() {
                    for rec in map.values_mut() {
                        if &rec.ip == ip {
                            rec.blocked = true;
                        }
                    }
                }
            }
            let msg = serde_json::json!({
                "kind": "session_revoked",
                "client_id": client_id,
                "ip": ip,
                "blocked": block_ip,
            })
            .to_string();
            let _ = self.event_tx.send(msg);
            self.push_log(
                "SESSION",
                if block_ip {
                    format!("Blocked and disconnected client {}", device_desc)
                } else {
                    format!("Revoked session for client {}", device_desc)
                },
            );
            true
        } else {
            false
        }
    }

    pub fn unblock_client_ip(&self, ip: &str) {
        if let Ok(mut blocked) = self.blocked_ips.write() {
            blocked.remove(ip);
        }
        if let Ok(mut map) = self.clients.write() {
            for rec in map.values_mut() {
                if rec.ip == ip {
                    rec.blocked = false;
                }
            }
        }
        self.push_log("SESSION", format!("Unblocked client IP {}", ip));
    }

    pub fn set_tunnel_state(&self, url: Option<String>, status: Option<String>) {
        if let Ok(mut guard) = self.tunnel_url.write() {
            *guard = url;
        }
        if let Ok(mut guard) = self.tunnel_status.write() {
            *guard = status;
        }
    }

    pub fn get_tunnel_url(&self) -> Option<String> {
        self.tunnel_url.read().ok().and_then(|g| g.clone())
    }

    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn get_tunnel_status(&self) -> Option<String> {
        self.tunnel_status.read().ok().and_then(|g| g.clone())
    }

    pub fn get_clipboard_snapshot(&self) -> (String, String) {
        self.clipboard_text
            .read()
            .map(|guard| (guard.0.clone(), guard.1.clone()))
            .unwrap_or_default()
    }

    pub fn update_clipboard_text(&self, raw_text: &str) -> (String, String) {
        self.update_clipboard_text_from(raw_text, "Host")
    }

    /// Writes the shared single slot and appends the text to the feed.
    pub fn update_clipboard_text_from(&self, raw_text: &str, sender: &str) -> (String, String) {
        let capped = truncate_utf8(raw_text, MAX_CLIPBOARD_BYTES);
        let updated_at = Local::now().format("%H:%M:%S").to_string();
        let char_count = capped.chars().count();
        if let Ok(mut guard) = self.clipboard_text.write() {
            *guard = (capped.clone(), updated_at.clone());
        }
        self.push_log(
            "CLIPBOARD",
            format!("Updated shared scratchpad ({} chars)", char_count),
        );
        self.record_clipboard_entry(&capped, sender);
        (capped, updated_at)
    }

    pub fn clipboard_history_snapshot(&self) -> Vec<ClipboardEntry> {
        self.clipboard_history
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    fn record_clipboard_entry(&self, text: &str, sender: &str) -> Option<ClipboardEntry> {
        if text.trim().is_empty() {
            return None;
        }
        let entry = ClipboardEntry {
            id: Uuid::new_v4().simple().to_string(),
            text: truncate_utf8(text, MAX_CLIPBOARD_BYTES),
            sender: sender.to_string(),
            created_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            pinned: false,
        };
        if let Ok(mut history) = self.clipboard_history.write() {
            history.insert(0, entry.clone());
            while history.len() > MAX_CLIPBOARD_HISTORY {
                // Evict the oldest unpinned entry first.
                match history.iter().rposition(|e| !e.pinned) {
                    Some(pos) => {
                        history.remove(pos);
                    }
                    None => {
                        history.pop();
                    }
                }
            }
        }
        self.broadcast_clipboard_change("append");
        Some(entry)
    }

    pub fn set_clipboard_pinned(&self, id: &str, pinned: bool) -> bool {
        let mut changed = false;
        if let Ok(mut history) = self.clipboard_history.write() {
            if let Some(entry) = history.iter_mut().find(|e| e.id == id) {
                entry.pinned = pinned;
                changed = true;
            }
        }
        if changed {
            self.broadcast_clipboard_change("pin");
        }
        changed
    }

    pub fn clear_clipboard_history(&self) {
        if let Ok(mut history) = self.clipboard_history.write() {
            history.clear();
        }
        self.broadcast_clipboard_change("clear");
    }

    fn broadcast_clipboard_change(&self, action: &str) {
        let msg = serde_json::json!({ "kind": "clipboard", "action": action }).to_string();
        let _ = self.event_tx.send(msg);
    }

    pub fn active_visitors_count(&self) -> u64 {
        self.active_visitors.load(Ordering::Relaxed)
    }

    pub fn broadcast_visitors_event(&self, count: u64) {
        let msg = serde_json::json!({
            "kind": "visitors",
            "count": count
        })
        .to_string();
        let _ = self.event_tx.send(msg);
    }

    pub fn broadcast_fs_change(&self, action: &str, path: &str) {
        let msg = serde_json::json!({
            "kind": "fs_change",
            "action": action,
            "path": path
        })
        .to_string();
        let _ = self.event_tx.send(msg);
    }

    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn set_speed_limit_kbps(&self, limit_kbps: u64) {
        self.speed_limit_kbps.store(limit_kbps, Ordering::Relaxed);
    }

    pub fn get_speed_limit_kbps(&self) -> u64 {
        self.speed_limit_kbps.load(Ordering::Relaxed)
    }

    pub async fn throttle_bytes(&self, bytes: usize) {
        let limit_kbps = self.get_speed_limit_kbps();
        if limit_kbps > 0 && bytes > 0 {
            let bytes_per_sec = (limit_kbps as f64) * 1024.0;
            let secs = (bytes as f64) / bytes_per_sec;
            if secs >= 0.001 {
                tokio::time::sleep(std::time::Duration::from_secs_f64(secs)).await;
            }
        }
    }

    pub fn add_uploaded_bytes(&self, n: u64) {
        self.total_uploaded_bytes.fetch_add(n, Ordering::Relaxed);
    }

    /// Drops upload sessions idle for longer than `UPLOAD_SESSION_MAX_AGE`
    /// and deletes their partial files.
    pub fn prune_upload_sessions(&self) {
        let stale: Vec<Arc<UploadSession>> = self
            .upload_sessions
            .read()
            .map(|map| {
                map.values()
                    .filter(|s| {
                        s.last_activity
                            .lock()
                            .map(|t| t.elapsed() > UPLOAD_SESSION_MAX_AGE)
                            .unwrap_or(false)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if stale.is_empty() {
            return;
        }
        if let Ok(mut map) = self.upload_sessions.write() {
            for session in &stale {
                map.retain(|_, s| !Arc::ptr_eq(s, session));
            }
        }
        for session in stale {
            let _ = std::fs::remove_file(&session.partial_path);
        }
    }

    /// Deletes every partial upload file, called when the server stops.
    pub fn cleanup_partial_uploads(&self) {
        let drained: Vec<Arc<UploadSession>> = self
            .upload_sessions
            .write()
            .map(|mut map| map.drain().map(|(_, s)| s).collect())
            .unwrap_or_default();
        for session in drained {
            let _ = std::fs::remove_file(&session.partial_path);
        }
    }

    pub fn add_downloaded_bytes(&self, n: u64) {
        self.total_downloaded_bytes.fetch_add(n, Ordering::Relaxed);
    }

    pub fn sample_traffic(&self) -> TrafficSnapshot {
        let now_up = self.total_uploaded_bytes.load(Ordering::Relaxed);
        let now_down = self.total_downloaded_bytes.load(Ordering::Relaxed);
        let limit = self.get_speed_limit_kbps();
        let visitors = self.active_visitors_count();
        let tunnel_url = self.get_tunnel_url();
        let (shared_dir, port, access_mode, bind_ip) = self
            .config
            .read()
            .map(|c| {
                (
                    c.primary_root(),
                    c.port,
                    c.access_mode.as_code().to_string(),
                    c.bind_ip.clone(),
                )
            })
            .unwrap_or_else(|_| (PathBuf::from("."), 8787, "read_write".to_string(), None));
        let active_ip = resolve_advertised_ip(bind_ip.as_deref());
        let lan_url = format!("https://{}:{}", active_ip, port);
        let mdns_url = format!("https://xshared.local:{}", port);

        if let Ok(mut guard) = self.traffic_sampler.write() {
            let elapsed = guard.0.elapsed().as_secs_f64();
            if elapsed >= 0.45 {
                let d_up = now_up.saturating_sub(guard.1);
                let d_down = now_down.saturating_sub(guard.2);
                let up_kbps = (d_up as f64 / 1024.0) / elapsed;
                let down_kbps = (d_down as f64 / 1024.0) / elapsed;
                let free_disk_bytes = available_disk_bytes(&shared_dir);
                let snap = TrafficSnapshot {
                    up_kbps,
                    down_kbps,
                    total_up_bytes: now_up,
                    total_down_bytes: now_down,
                    speed_limit_kbps: limit,
                    free_disk_bytes,
                    connected_visitors: visitors,
                    tunnel_url,
                    lan_url,
                    mdns_url,
                    access_mode,
                };
                *guard = (Instant::now(), now_up, now_down, snap.clone());
                return snap;
            }
            let mut snap = guard.3.clone();
            snap.total_up_bytes = now_up;
            snap.total_down_bytes = now_down;
            snap.speed_limit_kbps = limit;
            if snap.free_disk_bytes.is_none() {
                snap.free_disk_bytes = available_disk_bytes(&shared_dir);
                guard.3.free_disk_bytes = snap.free_disk_bytes;
            }
            snap.connected_visitors = visitors;
            snap.tunnel_url = tunnel_url;
            snap.lan_url = lan_url;
            snap.mdns_url = mdns_url;
            snap.access_mode = access_mode;
            return snap;
        }
        let free_disk_bytes = available_disk_bytes(&shared_dir);
        TrafficSnapshot {
            up_kbps: 0.0,
            down_kbps: 0.0,
            total_up_bytes: now_up,
            total_down_bytes: now_down,
            speed_limit_kbps: limit,
            free_disk_bytes,
            connected_visitors: visitors,
            tunnel_url,
            lan_url,
            mdns_url,
            access_mode,
        }
    }

    pub fn push_log(&self, action: impl Into<String>, detail: impl Into<String>) {
        if let Ok(mut logs) = self.logs.write() {
            logs.push(AccessLogEntry {
                timestamp: Local::now().format("%H:%M:%S").to_string(),
                action: action.into(),
                detail: detail.into(),
            });
            if logs.len() > 250 {
                logs.remove(0);
            }
        }
    }

    /// Remove links that can never be used again because their deadline passed.
    /// Exhausted links stay registered so `/s/<token>` can answer `410 Gone`
    /// instead of pretending the token never existed.
    fn prune_expired_shares(links: &mut HashMap<String, ShareLink>) {
        let now = Instant::now();
        links.retain(|_, link| !link.is_expired_at(now));
    }

    fn evict_oldest_share(links: &mut HashMap<String, ShareLink>) {
        if let Some(token) = links
            .values()
            .filter(|link| link.is_exhausted())
            .min_by_key(|link| link.created_at)
            .map(|link| link.token.clone())
        {
            links.remove(&token);
        }
    }

    pub fn create_share_link(
        &self,
        rel_path: &str,
        name: &str,
        kind: ShareKind,
        expiry: ShareExpiry,
        max_downloads: Option<u64>,
        bypass_password: bool,
    ) -> Result<ShareLink, String> {
        let now = Instant::now();
        let expires_at = expiry.ttl().map(|ttl| now + ttl);
        let mut guard = self
            .shares
            .write()
            .map_err(|_| "Share registry is unavailable.".to_string())?;

        Self::prune_expired_shares(&mut guard);

        if let Some(existing) = guard.values().find(|link| {
            link.rel_path == rel_path
                && link.kind == kind
                && link.expiry_code == expiry.as_code()
                && link.max_downloads == max_downloads
                && link.bypass_password == bypass_password
        }) {
            return Ok(existing.clone());
        }

        if guard.len() >= SHARE_MAX_ACTIVE {
            Self::evict_oldest_share(&mut guard);
        }
        if guard.len() >= SHARE_MAX_ACTIVE {
            return Err(format!(
                "Too many active share links (limit {}). Revoke an older link first.",
                SHARE_MAX_ACTIVE
            ));
        }

        let link = ShareLink {
            token: random_share_token(),
            rel_path: rel_path.to_string(),
            name: name.to_string(),
            kind,
            expiry_code: expiry.as_code().to_string(),
            expires_at,
            max_downloads: max_downloads.filter(|limit| *limit > 0),
            download_count: 0,
            view_count: 0,
            bypass_password,
            created_at: now,
            created_at_label: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        };
        guard.insert(link.token.clone(), link.clone());
        Ok(link)
    }

    pub fn share_link_dto(&self, link: &ShareLink) -> ShareLinkDto {
        let now = Instant::now();
        ShareLinkDto {
            token: link.token.clone(),
            url_path: format!("/s/{}", link.token),
            name: link.name.clone(),
            rel_path: link.rel_path.clone(),
            kind: link.kind.as_code().to_string(),
            expiry: link.expiry_code.clone(),
            created_at: link.created_at_label.clone(),
            expires_in_secs: link.remaining_secs_at(now),
            max_downloads: link.max_downloads,
            download_count: link.download_count,
            remaining_downloads: link.remaining_downloads(),
            view_count: link.view_count,
            bypass_password: link.bypass_password,
            status: if link.is_active_at(now) {
                "active".to_string()
            } else if link.is_expired_at(now) {
                "expired".to_string()
            } else {
                "exhausted".to_string()
            },
        }
    }

    pub fn list_share_links(&self) -> Vec<ShareLinkDto> {
        let active: Vec<ShareLink> = match self.shares.write() {
            Ok(mut guard) => {
                Self::prune_expired_shares(&mut guard);
                guard.values().cloned().collect()
            }
            Err(_) => Vec::new(),
        };
        let mut items: Vec<ShareLinkDto> = active
            .iter()
            .filter(|link| link.is_active_at(Instant::now()))
            .map(|link| self.share_link_dto(link))
            .collect();
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        items
    }

    pub fn revoke_share_link(&self, token: &str) -> bool {
        if let Ok(mut guard) = self.shares.write() {
            Self::prune_expired_shares(&mut guard);
            return guard.remove(token).is_some();
        }
        false
    }

    /// Look a token up without consuming a download slot.
    pub fn check_share_access(&self, token: &str) -> ShareAccess {
        let now = Instant::now();
        let mut guard = match self.shares.write() {
            Ok(g) => g,
            Err(_) => return ShareAccess::NotFound,
        };
        let outcome = match guard.get(token) {
            Some(link) if link.is_expired_at(now) => ShareAccess::Expired,
            Some(link) if link.is_exhausted() => ShareAccess::Exhausted,
            Some(_) => {
                if let Some(entry) = guard.get_mut(token) {
                    entry.view_count = entry.view_count.saturating_add(1);
                    ShareAccess::Active(Box::new(entry.clone()))
                } else {
                    ShareAccess::NotFound
                }
            }
            None => ShareAccess::NotFound,
        };
        outcome
    }

    /// Atomically reserve one download from the link quota before streaming begins.
    pub fn begin_share_transfer(&self, token: &str) -> ShareAccess {
        let now = Instant::now();
        let mut guard = match self.shares.write() {
            Ok(g) => g,
            Err(_) => return ShareAccess::NotFound,
        };
        match guard.get_mut(token) {
            Some(link) if link.is_expired_at(now) => ShareAccess::Expired,
            Some(link) if link.is_exhausted() => ShareAccess::Exhausted,
            Some(link) => {
                link.download_count = link.download_count.saturating_add(1);
                ShareAccess::Active(Box::new(link.clone()))
            }
            None => ShareAccess::NotFound,
        }
    }
}

pub(crate) struct ByteCountingReader<R> {
    inner: R,
    state: Arc<SharedServerState>,
    client_id: Option<String>,
    sleep_fut: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl<R> ByteCountingReader<R> {
    pub(crate) fn new(inner: R, state: Arc<SharedServerState>, client_id: Option<String>) -> Self {
        Self {
            inner,
            state,
            client_id,
            sleep_fut: None,
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for ByteCountingReader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if let Some(sleep) = &mut self.sleep_fut {
            match sleep.as_mut().poll(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(()) => {
                    self.sleep_fut = None;
                }
            }
        }

        let limit_kbps = self.state.get_speed_limit_kbps();
        let before = buf.filled().len();

        let poll = if limit_kbps > 0 && buf.remaining() > 16 * 1024 {
            let mut slice_buf = buf.take(16 * 1024);
            let p = Pin::new(&mut self.inner).poll_read(cx, &mut slice_buf);
            if let Poll::Ready(Ok(())) = &p {
                let n = slice_buf.filled().len();
                unsafe {
                    buf.assume_init(before + n);
                }
                buf.set_filled(before + n);
            }
            p
        } else {
            Pin::new(&mut self.inner).poll_read(cx, buf)
        };

        if let Poll::Ready(Ok(())) = &poll {
            let read_len = buf.filled().len().saturating_sub(before);
            if read_len > 0 {
                self.state.add_downloaded_bytes(read_len as u64);
                if let Some(ref cid) = self.client_id {
                    self.state.add_client_downloaded_bytes(cid, read_len as u64);
                }
                if limit_kbps > 0 {
                    let bytes_per_sec = (limit_kbps as f64) * 1024.0;
                    let secs = (read_len as f64) / bytes_per_sec;
                    if secs >= 0.001 {
                        let mut sleep =
                            Box::pin(tokio::time::sleep(std::time::Duration::from_secs_f64(secs)));
                        let _ = sleep.as_mut().poll(cx);
                        self.sleep_fut = Some(sleep);
                    }
                }
            }
        }
        poll
    }
}

pub fn detect_lan_ip() -> String {
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = socket.local_addr() {
                if let IpAddr::V4(ipv4) = addr.ip() {
                    if !ipv4.is_loopback() {
                        return ipv4.to_string();
                    }
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

/// WebDAV entry point. Everything under `/dav` is served here so Finder,
/// Explorer, Nautilus and the iOS Files app can mount the shared folders as a
/// network drive. Basic auth is accepted in addition to the session cookie,
/// because drive clients cannot run the web login flow.
async fn webdav_handler(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    body: Body,
) -> Response {
    if let Err(resp) = webdav_authorize(&state, &headers) {
        return resp;
    }
    if method == Method::OPTIONS {
        return webdav_options();
    }

    let (mounts, access_mode, allow_delete) = {
        let cfg = state.config.read().unwrap();
        (cfg.mounts.clone(), cfg.access_mode, cfg.allow_delete)
    };
    if access_mode == AccessMode::DropBox {
        return dav_text(
            StatusCode::FORBIDDEN,
            "WebDAV is disabled in Drop-Box (upload-only) mode.",
        );
    }

    let rel = match dav_path_from_uri(uri.path()) {
        Ok(rel) => rel,
        Err(msg) => return dav_text(StatusCode::BAD_REQUEST, msg),
    };

    let read_write = access_mode == AccessMode::ReadWrite;
    match method.as_str() {
        "PROPFIND" => dav_propfind(&headers, &mounts, &rel),
        "GET" | "HEAD" => {
            dav_get(state.clone(), &headers, &mounts, &rel, method == Method::HEAD).await
        }
        "PUT" => {
            if !read_write {
                return dav_text(StatusCode::FORBIDDEN, "Uploads are disabled in Read-Only mode.");
            }
            dav_put(&state, &headers, &mounts, &rel, body).await
        }
        "MKCOL" => {
            if !read_write {
                return dav_text(
                    StatusCode::FORBIDDEN,
                    "Folder creation is disabled in Read-Only mode.",
                );
            }
            dav_mkcol(&state, &mounts, &rel)
        }
        "DELETE" => {
            if !read_write || !allow_delete {
                return dav_text(StatusCode::FORBIDDEN, "File deletion is disabled by the host.");
            }
            dav_delete(&state, &mounts, &rel)
        }
        "MOVE" | "COPY" => {
            let is_move = method.as_str() == "MOVE";
            if !read_write || (is_move && !allow_delete) {
                return dav_text(StatusCode::FORBIDDEN, "This operation is disabled by the host.");
            }
            dav_move_or_copy(&state, &headers, &mounts, &rel, is_move)
        }
        "LOCK" => webdav_lock(),
        "UNLOCK" => StatusCode::NO_CONTENT.into_response(),
        _ => {
            let mut resp = dav_text(StatusCode::METHOD_NOT_ALLOWED, "Method not supported.");
            resp.headers_mut()
                .insert(header::ALLOW, header::HeaderValue::from_static(DAV_ALLOW));
            resp
        }
    }
}

const DAV_ALLOW: &str =
    "OPTIONS, GET, HEAD, PUT, DELETE, PROPFIND, MKCOL, MOVE, COPY, LOCK, UNLOCK";

fn webdav_authorize(state: &SharedServerState, headers: &HeaderMap) -> Result<(), Response> {
    let ip = extract_client_ip(headers);
    if state.is_ip_blocked(&ip) {
        return Err(dav_text(
            StatusCode::FORBIDDEN,
            "Your device IP has been blocked by the host.",
        ));
    }
    let required = {
        let cfg = state.config.read().unwrap();
        cfg.password.clone().filter(|p| !p.is_empty())
    };
    let Some(expected) = required else {
        return Ok(());
    };
    if is_authenticated(state, headers) {
        return Ok(());
    }
    if let Some(supplied) = basic_auth_password(headers) {
        if constant_time_eq(supplied.as_bytes(), expected.as_bytes()) {
            state.clear_login_failures(&ip);
            return Ok(());
        }
        state.record_login_failure(&ip, Instant::now());
    }
    Err(webdav_unauthorized())
}

pub(crate) fn basic_auth_password(headers: &HeaderMap) -> Option<String> {
    use base64::Engine;
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let encoded = raw
        .strip_prefix("Basic ")
        .or_else(|| raw.strip_prefix("basic "))?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let credentials = String::from_utf8(decoded).ok()?;
    // Any username is accepted; only the password is checked.
    credentials.split_once(':').map(|(_, pw)| pw.to_string())
}

fn webdav_unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [
            (
                header::WWW_AUTHENTICATE,
                "Basic realm=\"xshared\", charset=\"UTF-8\"",
            ),
            (header::CONTENT_LENGTH, "0"),
        ],
    )
        .into_response()
}

fn webdav_options() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::ALLOW, DAV_ALLOW)
        .header("dav", "1, 2")
        .header(header::CONTENT_LENGTH, "0")
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Reports support for exclusive write locks so Finder and Explorer will
/// write. Locks are not enforced: WebDAV is single-writer by design here.
// shortcut: lock tokens are cosmetic, add real lock tracking if concurrent writers appear
fn webdav_lock() -> Response {
    let token = format!("opaquelocktoken:{}", Uuid::new_v4());
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:prop xmlns:D=\"DAV:\"><D:lockdiscovery><D:activelock><D:locktype><D:write/></D:locktype><D:lockscope><D:exclusive/></D:lockscope><D:depth>infinity</D:depth><D:timeout>Second-3600</D:timeout><D:locktoken><D:href>{}</D:href></D:locktoken></D:activelock></D:lockdiscovery></D:prop>",
        token
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
        .header("lock-token", format!("<{}>", token))
        .body(Body::from(xml))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn dav_text(status: StatusCode, message: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        message.to_string(),
    )
        .into_response()
}

/// `/dav/a%20b/f` -> `a b/f`, sanitized so it can never climb out of a mount.
fn dav_path_from_uri(raw_path: &str) -> Result<String, &'static str> {
    let rest = raw_path.strip_prefix("/dav").unwrap_or(raw_path);
    let decoded = urlencoding::decode(rest)
        .map(|value| value.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    sanitize_subpath(&decoded).map(|path| path.to_string_lossy().replace('\\', "/"))
}

fn dav_href(rel: &str, is_dir: bool) -> String {
    let mut href = String::from("/dav/");
    let mut first = true;
    for segment in rel.split('/').filter(|s| !s.is_empty()) {
        if !first {
            href.push('/');
        }
        href.push_str(&urlencoding::encode(segment));
        first = false;
    }
    if is_dir && href != "/dav/" {
        href.push('/');
    }
    href
}

fn dav_http_date(time: Option<std::time::SystemTime>) -> Option<String> {
    let time = time?;
    let datetime: chrono::DateTime<chrono::Utc> = time.into();
    Some(datetime.format("%a, %d %b %Y %H:%M:%S GMT").to_string())
}

fn dav_entry_xml(
    href: &str,
    display_name: &str,
    is_dir: bool,
    size: u64,
    modified: Option<std::time::SystemTime>,
    content_type: &str,
) -> String {
    let resource_type = if is_dir { "<D:collection/>" } else { "" };
    let modified_xml = dav_http_date(modified)
        .map(|date| format!("<D:getlastmodified>{}</D:getlastmodified>", date))
        .unwrap_or_default();
    format!(
        "<D:response><D:href>{}</D:href><D:propstat><D:prop>\
<D:displayname>{}</D:displayname>\
<D:resourcetype>{}</D:resourcetype>\
<D:getcontentlength>{}</D:getcontentlength>\
<D:getcontenttype>{}</D:getcontenttype>\
{}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>\
<D:supportedlock><D:lockentry><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockentry></D:supportedlock><D:lockdiscovery/>\
</D:response>",
        escape_svg_text(href),
        escape_svg_text(display_name),
        resource_type,
        if is_dir { 0 } else { size },
        escape_svg_text(content_type),
        modified_xml,
    )
}

fn dav_propfind(
    headers: &HeaderMap,
    mounts: &[VirtualMount],
    rel: &str,
) -> Response {
    let depth = headers
        .get("depth")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("1")
        .trim()
        .to_string();
    // Depth infinity is treated as one level: full recursion can be huge and
    // every client that matters walks the tree one folder at a time.
    let include_children = !depth.eq_ignore_ascii_case("0");
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:multistatus xmlns:D=\"DAV:\">",
    );

    if mounts.len() > 1 && rel.is_empty() {
        xml.push_str(&dav_entry_xml(
            "/dav/",
            "xshared",
            true,
            0,
            None,
            "httpd/unix-directory",
        ));
        if include_children {
            for mount in mounts {
                let meta = std::fs::symlink_metadata(&mount.path).ok();
                xml.push_str(&dav_entry_xml(
                    &dav_href(&mount.name, true),
                    &mount.name,
                    true,
                    0,
                    meta.and_then(|m| m.modified().ok()),
                    "httpd/unix-directory",
                ));
            }
        }
        xml.push_str("</D:multistatus>");
        return dav_xml_response(xml);
    }

    let resolved = match resolve_virtual_path(mounts, rel) {
        Ok(resolved) => resolved,
        Err(msg) => return dav_text(StatusCode::BAD_REQUEST, &msg),
    };
    let Ok(meta) = std::fs::symlink_metadata(&resolved.target) else {
        return dav_text(StatusCode::NOT_FOUND, "Path not found.");
    };
    if meta.file_type().is_symlink() {
        return dav_text(StatusCode::FORBIDDEN, "Symbolic links are not served.");
    }
    let is_dir = meta.is_dir();
    let display_name = if rel.is_empty() {
        board_root_name(mounts)
    } else {
        rel.rsplit('/').next().unwrap_or(rel).to_string()
    };
    let content_type = if is_dir {
        "httpd/unix-directory".to_string()
    } else {
        mime_guess::from_path(&resolved.target)
            .first_or_octet_stream()
            .to_string()
    };
    xml.push_str(&dav_entry_xml(
        &dav_href(rel, is_dir),
        &display_name,
        is_dir,
        meta.len(),
        meta.modified().ok(),
        &content_type,
    ));

    if include_children && is_dir {
        if let Ok(read_dir) = std::fs::read_dir(&resolved.target) {
            for item in read_dir.flatten() {
                let name = item.file_name().to_string_lossy().to_string();
                if name == ".DS_Store" || is_reserved_entry(&name) {
                    continue;
                }
                let Ok(sym_meta) = std::fs::symlink_metadata(item.path()) else {
                    continue;
                };
                if sym_meta.file_type().is_symlink() {
                    continue;
                }
                let child_rel = if rel.is_empty() {
                    name.clone()
                } else {
                    format!("{}/{}", rel, name)
                };
                let child_dir = sym_meta.is_dir();
                let child_type = if child_dir {
                    "httpd/unix-directory".to_string()
                } else {
                    mime_guess::from_path(item.path())
                        .first_or_octet_stream()
                        .to_string()
                };
                xml.push_str(&dav_entry_xml(
                    &dav_href(&child_rel, child_dir),
                    &name,
                    child_dir,
                    sym_meta.len(),
                    sym_meta.modified().ok(),
                    &child_type,
                ));
            }
        }
    }

    xml.push_str("</D:multistatus>");
    dav_xml_response(xml)
}

fn dav_xml_response(xml: String) -> Response {
    (
        StatusCode::MULTI_STATUS,
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        xml,
    )
        .into_response()
}

async fn dav_get(
    state: Arc<SharedServerState>,
    headers: &HeaderMap,
    mounts: &[VirtualMount],
    rel: &str,
    head_only: bool,
) -> Response {
    let resolved = match resolve_virtual_path(mounts, rel) {
        Ok(resolved) => resolved,
        Err(msg) => return dav_text(StatusCode::BAD_REQUEST, &msg),
    };
    if !resolved.target.exists() || !resolved.target.is_file() {
        return dav_text(StatusCode::NOT_FOUND, "File not found.");
    }
    let response = build_file_response(state, headers.clone(), resolved.target, false).await;
    if head_only {
        let (parts, _) = response.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    response
}

async fn dav_put(
    state: &SharedServerState,
    headers: &HeaderMap,
    mounts: &[VirtualMount],
    rel: &str,
    body: Body,
) -> Response {
    if rel.trim_matches('/').is_empty() {
        return dav_text(StatusCode::METHOD_NOT_ALLOWED, "Cannot upload to /dav itself.");
    }
    let resolved = match resolve_virtual_path(mounts, rel) {
        Ok(resolved) => resolved,
        Err(msg) => return dav_text(StatusCode::BAD_REQUEST, &msg),
    };
    let target = resolved.target;
    if let Ok(meta) = std::fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() {
            return dav_text(StatusCode::FORBIDDEN, "Refusing to overwrite a symbolic link.");
        }
        if meta.is_dir() {
            return dav_text(StatusCode::CONFLICT, "A folder already exists at this path.");
        }
    }
    let Some(parent) = target.parent() else {
        return dav_text(StatusCode::CONFLICT, "Parent folder does not exist.");
    };
    if !parent.is_dir() {
        return dav_text(StatusCode::CONFLICT, "Parent folder does not exist.");
    }
    let content_len = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0);
    if let Some(free) = available_disk_bytes(parent) {
        if free < DISK_SAFETY_MARGIN_BYTES
            || free.saturating_sub(content_len) < DISK_SAFETY_MARGIN_BYTES
        {
            return dav_text(
                StatusCode::INSUFFICIENT_STORAGE,
                "Not enough free disk space on the host.",
            );
        }
    }
    let existed = target.exists();
    let mut file = match tokio::fs::File::create(&target).await {
        Ok(file) => file,
        Err(e) => {
            return dav_text(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Failed to create file: {}", e),
            )
        }
    };
    use futures_util::StreamExt;
    let stream = body
        .into_data_stream()
        .map(|chunk| chunk.map_err(std::io::Error::other));
    let mut reader = tokio_util::io::StreamReader::new(stream);
    if let Err(e) = tokio::io::copy(&mut reader, &mut file).await {
        drop(file);
        let _ = tokio::fs::remove_file(&target).await;
        return dav_text(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Failed to write file: {}", e),
        );
    }
    drop(file);
    state.push_log("WEBDAV", format!("Saved /{}", rel));
    state.broadcast_fs_change("upload", rel);
    if existed {
        StatusCode::NO_CONTENT.into_response()
    } else {
        StatusCode::CREATED.into_response()
    }
}

fn dav_mkcol(state: &SharedServerState, mounts: &[VirtualMount], rel: &str) -> Response {
    if rel.trim_matches('/').is_empty() {
        return dav_text(StatusCode::METHOD_NOT_ALLOWED, "Root already exists.");
    }
    let resolved = match resolve_virtual_path(mounts, rel) {
        Ok(resolved) => resolved,
        Err(msg) => return dav_text(StatusCode::BAD_REQUEST, &msg),
    };
    if resolved.target.exists() {
        return dav_text(StatusCode::METHOD_NOT_ALLOWED, "Path already exists.");
    }
    match std::fs::create_dir(&resolved.target) {
        Ok(()) => {
            state.push_log("WEBDAV", format!("Created folder /{}", rel));
            state.broadcast_fs_change("mkdir", rel);
            StatusCode::CREATED.into_response()
        }
        Err(e) => dav_text(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Failed to create folder: {}", e),
        ),
    }
}

fn dav_delete(state: &SharedServerState, mounts: &[VirtualMount], rel: &str) -> Response {
    if rel.trim_matches('/').is_empty() {
        return dav_text(StatusCode::FORBIDDEN, "Cannot delete the shared root.");
    }
    let resolved = match resolve_virtual_path(mounts, rel) {
        Ok(resolved) => resolved,
        Err(msg) => return dav_text(StatusCode::BAD_REQUEST, &msg),
    };
    let target = resolved.target;
    if !target.exists() {
        return dav_text(StatusCode::NOT_FOUND, "Path not found.");
    }
    if let Ok(meta) = std::fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() {
            return dav_text(StatusCode::FORBIDDEN, "Refusing to delete a symbolic link.");
        }
    }
    let result = if target.is_dir() {
        std::fs::remove_dir_all(&target)
    } else {
        std::fs::remove_file(&target)
    };
    match result {
        Ok(()) => {
            state.push_log("WEBDAV", format!("Deleted /{}", rel));
            state.broadcast_fs_change("delete", rel);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => dav_text(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Failed to delete: {}", e),
        ),
    }
}

fn dav_move_or_copy(
    state: &SharedServerState,
    headers: &HeaderMap,
    mounts: &[VirtualMount],
    rel: &str,
    is_move: bool,
) -> Response {
    if rel.trim_matches('/').is_empty() {
        return dav_text(StatusCode::FORBIDDEN, "Cannot move or copy the shared root.");
    }
    let Some(dest_rel) = dav_destination_path(headers) else {
        return dav_text(StatusCode::BAD_REQUEST, "Missing or invalid Destination header.");
    };
    if dest_rel.trim_matches('/').is_empty() {
        return dav_text(StatusCode::BAD_REQUEST, "Invalid destination path.");
    }
    let src = match resolve_virtual_path(mounts, rel) {
        Ok(resolved) => resolved,
        Err(msg) => return dav_text(StatusCode::BAD_REQUEST, &msg),
    };
    if !src.target.exists() {
        return dav_text(StatusCode::NOT_FOUND, "Source path not found.");
    }
    if let Ok(meta) = std::fs::symlink_metadata(&src.target) {
        if meta.file_type().is_symlink() {
            return dav_text(StatusCode::FORBIDDEN, "Refusing to move symbolic links.");
        }
    }
    let dest = match resolve_virtual_path(mounts, &dest_rel) {
        Ok(resolved) => resolved,
        Err(msg) => return dav_text(StatusCode::BAD_REQUEST, &msg),
    };
    if src.target == dest.target {
        return StatusCode::NO_CONTENT.into_response();
    }
    if src.target.is_dir() && dest.target.starts_with(&src.target) {
        return dav_text(StatusCode::CONFLICT, "Cannot copy a folder into itself.");
    }
    let overwrite = headers
        .get("overwrite")
        .and_then(|v| v.to_str().ok())
        .map(|v| !v.trim().eq_ignore_ascii_case("F"))
        .unwrap_or(true);
    if dest.target.exists() {
        if !overwrite {
            return dav_text(StatusCode::PRECONDITION_FAILED, "Destination already exists.");
        }
        let removed = if dest.target.is_dir() {
            std::fs::remove_dir_all(&dest.target)
        } else {
            std::fs::remove_file(&dest.target)
        };
        if let Err(e) = removed {
            return dav_text(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Failed to replace destination: {}", e),
            );
        }
    }
    if let Some(parent) = dest.target.parent() {
        if !parent.is_dir() {
            return dav_text(StatusCode::CONFLICT, "Destination folder does not exist.");
        }
    }

    let result = if is_move {
        std::fs::rename(&src.target, &dest.target)
            .or_else(|_| copy_path_tree(&src.target, &dest.target))
            .and_then(|_| {
                if is_move && src.target.exists() {
                    if src.target.is_dir() {
                        std::fs::remove_dir_all(&src.target)
                    } else {
                        std::fs::remove_file(&src.target)
                    }
                } else {
                    Ok(())
                }
            })
    } else {
        copy_path_tree(&src.target, &dest.target)
    };
    match result {
        Ok(()) => {
            state.push_log(
                "WEBDAV",
                format!(
                    "{} /{} -> /{}",
                    if is_move { "Moved" } else { "Copied" },
                    rel,
                    dest_rel
                ),
            );
            state.broadcast_fs_change(if is_move { "move" } else { "copy" }, &dest_rel);
            if is_move {
                state.broadcast_fs_change("move", rel);
                StatusCode::CREATED.into_response()
            } else {
                StatusCode::CREATED.into_response()
            }
        }
        Err(e) => dav_text(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Failed to {} path: {}", if is_move { "move" } else { "copy" }, e),
        ),
    }
}

fn dav_destination_path(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get("destination")?.to_str().ok()?.trim();
    let after_scheme = raw.split_once("://").map(|(_, rest)| rest).unwrap_or(raw);
    let path = after_scheme
        .find('/')
        .map(|index| &after_scheme[index..])
        .unwrap_or("/");
    dav_path_from_uri(path).ok()
}

fn copy_path_tree(src: &Path, dest: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dest)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_path_tree(&entry.path(), &dest.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(src, dest).map(|_| ())
    }
}

fn build_router(state: Arc<SharedServerState>) -> Router {
    Router::new()
        .route("/", get(serve_index))
        .route("/assets/fonts/UncutSans-Variable.woff2", get(serve_font))
        .route("/assets/icons/app-icon.svg", get(serve_icon_svg))
        .route("/assets/icons/app-icon.png", get(serve_icon_png))
        .route("/api/login", post(api_login))
        .route("/api/logout", post(api_logout))
        .route("/api/sessions", get(api_sessions))
        .route("/api/sessions/revoke", post(api_revoke_session))
        .route("/api/list", get(api_list))
        .route("/api/search", get(api_search))
        .route("/api/stats", get(api_stats))
        .route("/api/clipboard", get(api_get_clipboard).post(api_post_clipboard))
        .route(
            "/api/clipboard/history",
            get(api_clipboard_history).post(api_clipboard_history_append),
        )
        .route("/api/clipboard/history/pin", post(api_clipboard_history_pin))
        .route(
            "/api/clipboard/history/clear",
            post(api_clipboard_history_clear),
        )
        .route("/api/events", get(api_events))
        .route("/api/qr", get(api_qr))
        .route("/api/ca.crt", get(api_ca_crt))
        .route("/api/ca.mobileconfig", get(api_ca_mobileconfig))
        .route("/api/upload", post(api_upload))
        .route("/api/upload/init", post(api_upload_init))
        .route("/api/upload/chunk", put(api_upload_chunk))
        .route("/api/upload/complete", post(api_upload_complete))
        .route("/api/mkdir", post(api_mkdir))
        .route("/api/rename", post(api_rename))
        .route("/api/move", post(api_move))
        .route("/api/copy", post(api_copy))
        .route("/api/download", get(api_download))
        .route("/api/view", get(api_view))
        .route("/api/thumb", get(api_thumb))
        .route("/api/zip", get(api_zip))
        .route("/api/zip-multi", post(api_zip_multi))
        .route("/api/share", get(api_share_list).post(api_share_create))
        .route("/api/share/{token}", delete(api_share_revoke))
        .route("/s/{token}", get(share_page))
        .route("/s/{token}/download", get(share_download))
        .route("/s/{token}/zip", get(share_zip))
        .route("/api/delete", delete(api_delete))
        .route("/api/trash", get(api_trash_list))
        .route("/api/trash/restore", post(api_trash_restore))
        .route("/api/trash/empty", post(api_trash_empty))
        .route("/dav", any(webdav_handler))
        .route("/dav/{*path}", any(webdav_handler))
        .layer(axum::middleware::from_fn(security_headers_middleware))
        .layer(DefaultBodyLimit::max(20 * 1024 * 1024 * 1024))
        .with_state(state)
}

/// Maps an absolute watcher path back to the client-facing folder path, or
/// `None` when the event is noise (reserved folders, partial uploads, temp files).
fn fs_event_dir(roots: &[(String, PathBuf)], changed: &Path) -> Option<String> {
    for (name, root) in roots {
        let Ok(rel) = changed.strip_prefix(root) else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            return None;
        }
        let noisy = rel.components().any(|comp| match comp {
            Component::Normal(seg) => {
                let seg = seg.to_string_lossy();
                seg == ".DS_Store" || is_reserved_entry(&seg)
            }
            _ => false,
        });
        if noisy {
            return None;
        }
        let parent = rel
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_string_lossy()
            .replace('\\', "/");
        return Some(if roots.len() > 1 {
            if parent.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", name, parent)
            }
        } else {
            parent
        });
    }
    None
}

/// Watches every mount for host-side changes and republishes them as
/// `fs_change` events, so Finder/Explorer edits reach connected browsers.
/// Events are coalesced per folder on a short timer.
fn spawn_fs_watcher(state: Arc<SharedServerState>, stop: Arc<std::sync::atomic::AtomicBool>) {
    use notify::{RecursiveMode, Watcher};

    let mounts = match state.config.read() {
        Ok(cfg) => cfg.mounts.clone(),
        Err(_) => return,
    };
    if mounts.is_empty() {
        return;
    }
    let roots: Vec<(String, PathBuf)> = mounts
        .iter()
        .map(|mount| (mount.name.clone(), mount.path.clone()))
        .collect();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = match notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    }) {
        Ok(w) => w,
        Err(e) => {
            state.push_log("WATCH", format!("File watcher unavailable: {}", e));
            return;
        }
    };
    for (name, root) in &roots {
        if let Err(e) = watcher.watch(root, RecursiveMode::Recursive) {
            state.push_log("WATCH", format!("Cannot watch {}: {}", name, e));
        }
    }
    std::thread::spawn(move || {
        let _watcher = watcher;
        let mut pending: HashSet<String> = HashSet::new();
        let mut last_flush = Instant::now();
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            match rx.recv_timeout(std::time::Duration::from_millis(400)) {
                Ok(Ok(event)) => {
                    for path in event.paths {
                        if let Some(dir) = fs_event_dir(&roots, &path) {
                            pending.insert(dir);
                        }
                    }
                }
                Ok(Err(_)) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if !pending.is_empty() && last_flush.elapsed() >= std::time::Duration::from_millis(400)
            {
                for dir in pending.drain() {
                    state.broadcast_fs_change("external", &dir);
                }
                last_flush = Instant::now();
            }
        }
    });
}

pub async fn run_http_server(
    state: Arc<SharedServerState>,
    port: u16,
    mut shutdown_rx: oneshot::Receiver<()>,
) -> Result<(), String> {
    let app = build_router(state.clone());
    let tls_acceptor = build_tls_acceptor_with_local_ca(&state)?;
    let advertised_ip = state.advertised_ip();
    let mdns_daemon = start_mdns_responder(&state, &advertised_ip, port);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Failed to bind port {}: {}", port, e))?;

    state.push_log(
        "SERVER",
        format!(
            "HTTPS server listening on https://{}:{} & https://xshared.local:{}",
            advertised_ip, port, port
        ),
    );

    let watch_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    spawn_fs_watcher(state.clone(), watch_stop.clone());

    loop {
        tokio::select! {
            _ = &mut shutdown_rx => {
                watch_stop.store(true, Ordering::Relaxed);
                if let Some(d) = mdns_daemon {
                    drop(d);
                }
                state.cleanup_partial_uploads();
                break;
            }
            accept_res = listener.accept() => {
                let (stream, remote_addr) = match accept_res {
                    Ok(pair) => pair,
                    Err(_) => continue,
                };
                let acceptor = tls_acceptor.clone();
                let router = app.clone();
                let lan_ip = state.advertised_ip();

                tokio::spawn(async move {
                    let mut peek_buf = [0u8; 1];
                    let is_tls = match stream.peek(&mut peek_buf).await {
                        Ok(n) if n > 0 => peek_buf[0] == 0x16,
                        _ => false,
                    };

                    if is_tls {
                        if let Ok(tls_stream) = acceptor.accept(stream).await {
                            let io = hyper_util::rt::TokioIo::new(tls_stream);
                            let peer_ip_str = remote_addr.ip().to_string();
                            let service = hyper::service::service_fn(move |mut req: hyper::Request<hyper::body::Incoming>| {
                                let mut svc = router.clone();
                                if let Ok(val) = axum::http::HeaderValue::from_str(&peer_ip_str) {
                                    req.headers_mut().insert("x-xshared-peer-ip", val);
                                }
                                async move {
                                    tower_service::Service::call(&mut svc, req.map(Body::new)).await
                                }
                            });
                            let _ = hyper_util::server::conn::auto::Builder::new(
                                hyper_util::rt::TokioExecutor::new(),
                            )
                            .serve_connection(io, service)
                            .await;
                        }
                    } else {
                        // Force plain HTTP connections to redirect to HTTPS on the same port
                        let io = hyper_util::rt::TokioIo::new(stream);
                        let fallback_host = format!("{}:{}", lan_ip, port);
                        let redirect_svc = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                            let host = req
                                .headers()
                                .get(header::HOST)
                                .and_then(|h| h.to_str().ok())
                                .unwrap_or(&fallback_host)
                                .to_string();
                            let path_and_q = req
                                .uri()
                                .path_and_query()
                                .map(|pq| pq.as_str())
                                .unwrap_or("/");
                            let target = format!("https://{}{}", host, path_and_q);
                            async move {
                                Ok::<_, std::convert::Infallible>(
                                    Response::builder()
                                        .status(StatusCode::TEMPORARY_REDIRECT)
                                        .header(header::LOCATION, target)
                                        .body(Body::empty())
                                        .unwrap(),
                                )
                            }
                        });
                        let _ = hyper_util::server::conn::auto::Builder::new(
                            hyper_util::rt::TokioExecutor::new(),
                        )
                        .serve_connection(io, redirect_svc)
                        .await;
                        let _ = remote_addr;
                    }
                });
            }
        }
    }

    Ok(())
}

fn resolve_ca_storage_dir() -> Option<PathBuf> {
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
        if exe_dir.join("xshared.json").exists() {
            return Some(exe_dir);
        }
    }
    dirs::config_dir().map(|d| d.join("xshared"))
}

fn build_root_ca_params() -> rcgen::CertificateParams {
    let mut params = rcgen::CertificateParams::default();
    let mut dn = rcgen::DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, "xshared Local Root CA");
    dn.push(rcgen::DnType::OrganizationName, "xshared");
    params.distinguished_name = dn;
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
        rcgen::KeyUsagePurpose::DigitalSignature,
    ];
    params
}

fn load_or_create_root_ca() -> Result<(rcgen::Certificate, rcgen::KeyPair, String, Vec<u8>), String>
{
    let ca_dir = resolve_ca_storage_dir();
    if let Some(ref dir) = ca_dir {
        let cert_path = dir.join("root-ca.pem");
        let key_path = dir.join("root-ca-key.pem");
        if let (Ok(cert_pem), Ok(key_pem)) = (
            std::fs::read_to_string(&cert_path),
            std::fs::read_to_string(&key_path),
        ) {
            if let Ok(key_pair) = rcgen::KeyPair::from_pem(&key_pem) {
                let ca_params = build_root_ca_params();
                if let Ok(ca_cert) = ca_params.self_signed(&key_pair) {
                    let parsed_der = {
                        let mut reader = std::io::BufReader::new(cert_pem.as_bytes());
                        let out = rustls_pemfile::certs(&mut reader)
                            .next()
                            .and_then(|res| res.ok())
                            .map(|der| der.to_vec());
                        out
                    };
                    if let Some(saved_der) = parsed_der {
                        return Ok((ca_cert, key_pair, cert_pem, saved_der));
                    }
                }
            }
        }
    }

    let key_pair =
        rcgen::KeyPair::generate().map_err(|e| format!("Failed to generate Root CA key: {}", e))?;
    let ca_params = build_root_ca_params();
    let ca_cert = ca_params
        .self_signed(&key_pair)
        .map_err(|e| format!("Failed to self-sign Root CA: {}", e))?;
    let cert_pem = ca_cert.pem();
    let cert_der = ca_cert.der().to_vec();
    let key_pem = key_pair.serialize_pem();

    if let Some(ref dir) = ca_dir {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(dir.join("root-ca.pem"), &cert_pem);
        let _ = std::fs::write(dir.join("root-ca-key.pem"), &key_pem);
    }

    Ok((ca_cert, key_pair, cert_pem, cert_der))
}

fn build_tls_acceptor_with_local_ca(
    state: &SharedServerState,
) -> Result<tokio_rustls::TlsAcceptor, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (ca_cert, ca_key, ca_pem, ca_der) = load_or_create_root_ca()?;

    if let Ok(mut guard) = state.root_ca_pem.write() {
        *guard = ca_pem;
    }
    if let Ok(mut guard) = state.root_ca_der.write() {
        *guard = ca_der.clone();
    }

    let mut subject_alt_names = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "xshared.local".to_string(),
    ];
    let adv_ip = state.advertised_ip();
    if !subject_alt_names.contains(&adv_ip) {
        subject_alt_names.push(adv_ip);
    }
    for iface in list_network_interfaces() {
        if !subject_alt_names.contains(&iface.ip) {
            subject_alt_names.push(iface.ip);
        }
    }

    let mut leaf_params = rcgen::CertificateParams::new(subject_alt_names)
        .map_err(|e| format!("Failed to build leaf TLS SANs: {}", e))?;
    let mut dn = rcgen::DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, "xshared.local");
    dn.push(rcgen::DnType::OrganizationName, "xshared");
    leaf_params.distinguished_name = dn;
    leaf_params.is_ca = rcgen::IsCa::NoCa;
    leaf_params.key_usages = vec![
        rcgen::KeyUsagePurpose::DigitalSignature,
        rcgen::KeyUsagePurpose::KeyEncipherment,
    ];
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];

    let leaf_key =
        rcgen::KeyPair::generate().map_err(|e| format!("Failed to generate leaf TLS key: {}", e))?;
    let leaf_cert = leaf_params
        .signed_by(&leaf_key, &ca_cert, &ca_key)
        .map_err(|e| format!("Failed to sign leaf TLS certificate: {}", e))?;

    let leaf_der = rustls::pki_types::CertificateDer::from(leaf_cert);
    let root_der = rustls::pki_types::CertificateDer::from(ca_der);
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(
        rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
    );

    let mut server_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![leaf_der, root_der], key_der)
        .map_err(|e| format!("Failed to configure TLS: {}", e))?;
    server_config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];

    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(server_config)))
}

enum MdnsHandle {
    #[cfg(target_os = "macos")]
    MacDnsSd(std::process::Child),
    Daemon(mdns_sd::ServiceDaemon),
}

impl Drop for MdnsHandle {
    fn drop(&mut self) {
        match self {
            #[cfg(target_os = "macos")]
            Self::MacDnsSd(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            Self::Daemon(daemon) => {
                let _ = daemon.shutdown();
            }
        }
    }
}

fn start_mdns_responder(
    state: &SharedServerState,
    advertised_ip: &str,
    port: u16,
) -> Option<MdnsHandle> {
    #[cfg(target_os = "macos")]
    {
        if let Ok(child) = std::process::Command::new("/usr/bin/dns-sd")
            .args([
                "-P",
                "xshared",
                "_https._tcp",
                "local",
                &port.to_string(),
                "xshared.local.",
                advertised_ip,
                "path=/",
                "app=xshared",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            state.push_log(
                "MDNS",
                format!(
                    "Broadcasting ZeroConf mDNS (Bonjour) https://xshared.local:{} -> {}",
                    port, advertised_ip
                ),
            );
            return Some(MdnsHandle::MacDnsSd(child));
        }
    }

    let daemon = mdns_sd::ServiceDaemon::new().ok()?;
    let _ = daemon.disable_interface(mdns_sd::IfKind::All);
    if let Ok(ip) = advertised_ip.parse::<std::net::IpAddr>() {
        let _ = daemon.enable_interface(ip);
    } else {
        let _ = daemon.enable_interface(mdns_sd::IfKind::IPv4);
    }

    let service_type = "_https._tcp.local.";
    let instance_name = "xshared";
    let host_name = "xshared.local.";
    let props = [("path", "/"), ("app", "xshared")];

    if let Ok(service_info) = mdns_sd::ServiceInfo::new(
        service_type,
        instance_name,
        host_name,
        advertised_ip,
        port,
        &props[..],
    ) {
        if daemon.register(service_info).is_ok() {
            state.push_log(
                "MDNS",
                format!(
                    "Broadcasting ZeroConf mDNS https://xshared.local:{} -> {}",
                    port, advertised_ip
                ),
            );
            return Some(MdnsHandle::Daemon(daemon));
        }
    }
    None
}

async fn api_ca_crt(State(state): State<Arc<SharedServerState>>) -> Response {
    let pem = state
        .root_ca_pem
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    if pem.is_empty() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Root CA certificate not initialized." })),
        )
            .into_response();
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/x-x509-ca-cert")
        .header(
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"xshared-root-ca.crt\"",
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(pem))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn api_ca_mobileconfig(State(state): State<Arc<SharedServerState>>) -> Response {
    use base64::Engine;
    let der = state
        .root_ca_der
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    if der.is_empty() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Root CA certificate not initialized." })),
        )
            .into_response();
    }
    let b64_cert = base64::engine::general_purpose::STANDARD.encode(&der);
    let profile_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>PayloadContent</key>
    <array>
        <dict>
            <key>PayloadCertificateFileName</key>
            <string>xshared-root-ca.cer</string>
            <key>PayloadContent</key>
            <data>{b64}</data>
            <key>PayloadDescription</key>
            <string>Installs the xshared Local Root CA certificate for encrypted LAN &amp; mDNS (xshared.local) connections.</string>
            <key>PayloadDisplayName</key>
            <string>xshared Local Root CA</string>
            <key>PayloadIdentifier</key>
            <string>io.github.mrbvrz.xshared.rootca.cert</string>
            <key>PayloadType</key>
            <string>com.apple.security.root</string>
            <key>PayloadUUID</key>
            <string>A18C4E90-7A3D-4F22-9C1B-8E5D2F104A01</string>
            <key>PayloadVersion</key>
            <integer>1</integer>
        </dict>
    </array>
    <key>PayloadDescription</key>
    <string>Trusts the local xshared HTTPS Root CA on iOS, iPadOS, and macOS.</string>
    <key>PayloadDisplayName</key>
    <string>xshared Local HTTPS Root CA</string>
    <key>PayloadIdentifier</key>
    <string>io.github.mrbvrz.xshared.rootca</string>
    <key>PayloadRemovalDisallowed</key>
    <false/>
    <key>PayloadType</key>
    <string>Configuration</string>
    <key>PayloadUUID</key>
    <string>A18C4E90-7A3D-4F22-9C1B-8E5D2F104A00</string>
    <key>PayloadVersion</key>
    <integer>1</integer>
</dict>
</plist>"#,
        b64 = b64_cert
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/x-apple-aspen-config")
        .header(
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"xshared-root-ca.mobileconfig\"",
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(profile_xml))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn blocked_client_json_response() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(serde_json::json!({
            "blocked": true,
            "error": "Access blocked by host."
        })),
    )
        .into_response()
}

fn blocked_client_html_response() -> Response {
    let html = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>xshared | Access Blocked</title>
  <style>
    @font-face {
      font-family: "Uncut Sans";
      src: url("/assets/fonts/UncutSans-Variable.woff2") format("woff2");
      font-weight: 100 900;
      font-display: swap;
    }
    :root {
      --bg: #141210;
      --card: #1E1B18;
      --card-alt: #28231F;
      --ink: #F5EFE6;
      --ink-soft: #B9ADA0;
      --accent: #E06D3B;
      --accent-ink: #141210;
      --border: rgba(245, 239, 230, 0.12);
    }
    @media (prefers-color-scheme: light) {
      :root {
        --bg: #F5F0E6;
        --card: #EBE4D6;
        --card-alt: #DFD6C4;
        --ink: #1E1B18;
        --ink-soft: #5E5348;
        --accent: #C85A28;
        --accent-ink: #FFFDF9;
        --border: rgba(30, 27, 24, 0.14);
      }
    }
    * { box-sizing: border-box; margin: 0; padding: 0; }
    body {
      min-height: 100dvh;
      display: grid;
      place-items: center;
      padding: 24px;
      background: var(--bg);
      color: var(--ink);
      font-family: "Uncut Sans", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
    }
    .card {
      width: min(460px, 100%);
      background: var(--card);
      border: 1px solid var(--border);
      border-radius: 18px;
      padding: 32px 28px;
      text-align: center;
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 14px;
    }
    .badge {
      width: 52px;
      height: 52px;
      border-radius: 14px;
      background: var(--card-alt);
      color: var(--accent);
      display: inline-flex;
      align-items: center;
      justify-content: center;
    }
    h1 { font-size: 1.25rem; font-weight: 700; line-height: 1.3; }
    p { font-size: 0.94rem; color: var(--ink-soft); line-height: 1.5; }
    .sub-id {
      font-size: 0.86rem;
      color: var(--ink-soft);
      border-top: 1px solid var(--border);
      padding-top: 12px;
      width: 100%;
    }
    button {
      margin-top: 6px;
      border: 0;
      border-radius: 10px;
      padding: 10px 18px;
      background: var(--accent);
      color: var(--accent-ink);
      font: inherit;
      font-weight: 600;
      cursor: pointer;
    }
  </style>
</head>
<body>
  <main class="card" role="alert">
    <div class="badge" aria-hidden="true">
      <svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <path d="M5 13a2 2 0 0 1 2 -2h10a2 2 0 0 1 2 2v6a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-6z" />
        <path d="M11 16a1 1 0 1 0 2 0a1 1 0 0 0 -2 0" />
        <path d="M8 11v-4a4 4 0 1 1 8 0v4" />
      </svg>
    </div>
    <h1>Access Blocked by Host</h1>
    <p>This device has been disconnected and blocked by the xshared host. Ask the host to unblock your device before retrying.</p>
    <div class="sub-id">
      <strong>Akses Diblokir oleh Host</strong><br>
      Perangkat ini telah diputuskan dan diblokir oleh host xshared. Minta host untuk membuka blokir sebelum mencoba lagi.
    </div>
    <button type="button" onclick="location.reload()">Retry / Coba Lagi</button>
  </main>
</body>
</html>"#;
    (
        StatusCode::FORBIDDEN,
        [
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        Html(html),
    )
        .into_response()
}

async fn serve_index(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
) -> Response {
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return blocked_client_html_response();
    }
    let mut response = Html(INDEX_HTML).into_response();
    apply_page_security_headers(&mut response);
    response
}

fn apply_page_security_headers(response: &mut Response) {
    if let Ok(value) = axum::http::HeaderValue::from_str(CONTENT_SECURITY_POLICY) {
        response
            .headers_mut()
            .insert(header::CONTENT_SECURITY_POLICY, value);
    }
    let headers = response.headers_mut();
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::X_FRAME_OPTIONS, "SAMEORIGIN".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
}

/// Router-wide layer so every answer, including errors and SSE, carries the
/// strict page headers. Handlers that need a looser CSP (inline file previews)
/// already set their own value, which this leaves untouched.
async fn security_headers_middleware(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let mut response = next.run(request).await;
    // Explicit CSP from a handler wins. A stray one inherited from the request
    // must not shadow our policy after compression or nested layers.
    if !response.headers().contains_key(header::CONTENT_SECURITY_POLICY)
        || response
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim().is_empty())
            .unwrap_or(true)
    {
        apply_page_security_headers(&mut response);
    } else {
        let headers = response.headers_mut();
        headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
        headers.insert(header::X_FRAME_OPTIONS, "SAMEORIGIN".parse().unwrap());
        headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    }
    response
}

async fn serve_font() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "font/woff2"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        UNCUT_WOFF2,
    )
}

async fn serve_icon_svg() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        APP_ICON_SVG,
    )
}

async fn serve_icon_png() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        APP_ICON_PNG,
    )
}

async fn api_stats(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
) -> Response {
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return blocked_client_json_response();
    }
    let snap = state.sample_traffic();
    (StatusCode::OK, Json(snap)).into_response()
}

struct VisitorConnectionGuard {
    state: Arc<SharedServerState>,
    ip: String,
    ua: String,
}

impl Drop for VisitorConnectionGuard {
    fn drop(&mut self) {
        self.state.touch_client(&self.ip, &self.ua, None, -1);
        let prev = self.state.active_visitors.fetch_sub(1, Ordering::Relaxed);
        let next = prev.saturating_sub(1);
        self.state.broadcast_visitors_event(next);
    }
}

struct SseVisitorReader<R> {
    inner: R,
    _guard: VisitorConnectionGuard,
}

impl<R: AsyncRead + Unpin> AsyncRead for SseVisitorReader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

async fn api_events(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
) -> Response {
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return blocked_client_json_response();
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let ua = extract_user_agent(&headers);
    let session_tok = extract_session_token(&headers);
    let client_id = state.touch_client(&ip, &ua, session_tok.as_deref(), 1);

    let count = state.active_visitors.fetch_add(1, Ordering::Relaxed) + 1;
    state.broadcast_visitors_event(count);
    let mut event_rx = state.event_tx.subscribe();

    let guard = VisitorConnectionGuard {
        state: state.clone(),
        ip: ip.clone(),
        ua,
    };

    let (mut writer, reader) = tokio::io::duplex(4096);
    tokio::spawn(async move {
        let initial_payload = format!(
            "data: {}\n\n",
            serde_json::json!({
                "kind": "visitors",
                "count": count
            })
        );
        if writer.write_all(initial_payload.as_bytes()).await.is_err() {
            return;
        }

        let mut keepalive = tokio::time::interval(std::time::Duration::from_secs(15));
        keepalive.tick().await;

        loop {
            tokio::select! {
                _ = keepalive.tick() => {
                    if writer.write_all(b": keep-alive\n\n").await.is_err() {
                        break;
                    }
                }
                msg_res = event_rx.recv() => {
                    match msg_res {
                        Ok(json_msg) => {
                            let should_disconnect = serde_json::from_str::<serde_json::Value>(&json_msg)
                                .ok()
                                .map(|val| {
                                    val.get("kind").and_then(|v| v.as_str()) == Some("session_revoked")
                                        && (val.get("client_id").and_then(|v| v.as_str()) == Some(client_id.as_str())
                                            || val.get("ip").and_then(|v| v.as_str()) == Some(ip.as_str()))
                                })
                                .unwrap_or(false);
                            let line = format!("data: {}\n\n", json_msg);
                            let _ = writer.write_all(line.as_bytes()).await;
                            if should_disconnect {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    let guarded_reader = SseVisitorReader {
        inner: reader,
        _guard: guard,
    };
    let stream = ReaderStream::new(guarded_reader);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache, no-transform")
        .header(header::CONNECTION, "keep-alive")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub fn render_qr_svg(content: &str, dark_hex: &str, light_hex: &str) -> String {
    use qrcode::{Color, QrCode};

    let code = match QrCode::new(content.as_bytes()) {
        Ok(c) => c,
        Err(_) => return String::new(),
    };
    let width = code.width();
    let quiet = 2usize;
    let total = width + quiet * 2;
    let colors = code.to_colors();

    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {t} {t}" width="220" height="220" shape-rendering="crispEdges"><rect width="{t}" height="{t}" rx="1.5" fill="{bg}"/>"##,
        t = total,
        bg = light_hex
    );

    for y in 0..width {
        for x in 0..width {
            if colors[y * width + x] == Color::Dark {
                svg.push_str(&format!(
                    r##"<rect x="{}" y="{}" width="1" height="1" fill="{}"/>"##,
                    x + quiet,
                    y + quiet,
                    dark_hex
                ));
            }
        }
    }
    svg.push_str("</svg>");
    svg
}

#[derive(Deserialize)]
struct QrQuery {
    #[serde(default)]
    url: String,
}

async fn api_qr(
    State(state): State<Arc<SharedServerState>>,
    Query(q): Query<QrQuery>,
) -> Response {
    let trimmed = q.url.trim();
    let target_url = if trimmed.is_empty()
        || trimmed.len() > 512
        || (!trimmed.starts_with("https://") && !trimmed.starts_with("http://"))
    {
        let port = state.config.read().map(|c| c.port).unwrap_or(8787);
        format!("https://{}:{}", detect_lan_ip(), port)
    } else {
        trimmed.to_string()
    };
    let svg = render_qr_svg(&target_url, "#161413", "#FAF8F5");
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        svg,
    )
        .into_response()
}

fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    let cookie_str = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in cookie_str.split(';') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix("xshared_session=") {
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

pub(crate) fn is_authenticated(state: &SharedServerState, headers: &HeaderMap) -> bool {
    let ip = extract_client_ip(headers);
    if state.is_ip_blocked(&ip) {
        return false;
    }
    let ua = extract_user_agent(headers);
    let session_tok = extract_session_token(headers);

    let required_pw = {
        let cfg = state.config.read().unwrap();
        cfg.password.clone().filter(|p| !p.is_empty())
    };

    if required_pw.is_none() {
        state.touch_client(&ip, &ua, session_tok.as_deref(), 0);
        return true;
    }

    if let Some(token) = session_tok {
        let valid = state
            .sessions
            .read()
            .map(|sessions| sessions.contains(&token))
            .unwrap_or(false);
        if valid {
            state.touch_client(&ip, &ua, Some(&token), 0);
            return true;
        }
    }
    false
}

fn unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({
            "error": "Password authentication required or session revoked."
        })),
    )
        .into_response()
}

fn origin_matches_host(origin: &str, host_header: Option<&str>) -> bool {
    let rest = match origin
        .trim()
        .strip_prefix("https://")
        .or_else(|| origin.trim().strip_prefix("http://"))
    {
        Some(rest) => rest,
        None => return false,
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return false;
    }
    match host_header.map(|h| h.trim()) {
        Some(host) if !host.is_empty() => authority.eq_ignore_ascii_case(host),
        _ => true,
    }
}

/// Cross-site request guard for mutating endpoints. A present Origin (or, when
/// absent, Referer) must point back at the request Host. Missing Origin stays
/// allowed so the desktop app and curl keep working; the session cookie is
/// SameSite=Strict, so browsers never attach it to a cross-site POST anyway.
fn same_origin(headers: &HeaderMap) -> Result<(), Response> {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|h| h.to_string());
    let candidate = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_string())
        .or_else(|| {
            headers
                .get(header::REFERER)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.to_string())
        });
    match candidate {
        Some(origin) if origin_matches_host(&origin, host.as_deref()) => Ok(()),
        Some(_) => Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "Cross-origin request rejected."
            })),
        )
            .into_response()),
        None => Ok(()),
    }
}

fn sanitize_subpath(raw: &str) -> Result<PathBuf, &'static str> {
    let normalized = raw.replace('\\', "/");
    let mut clean = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(segment) => clean.push(segment),
            Component::CurDir => {}
            Component::RootDir => {}
            Component::ParentDir | Component::Prefix(_) => {
                return Err("Directory path not allowed.");
            }
        }
    }
    Ok(clean)
}

fn resolve_safe_path(root: &Path, raw_subpath: &str) -> Result<(PathBuf, PathBuf), String> {
    let canonical_root = std::fs::canonicalize(root)
        .map_err(|e| format!("Shared root directory is not accessible: {}", e))?;
    let rel = sanitize_subpath(raw_subpath).map_err(|e| e.to_string())?;
    let target = canonical_root.join(&rel);

    if target.exists() {
        let canonical_target = std::fs::canonicalize(&target)
            .map_err(|e| format!("Failed to resolve file path: {}", e))?;
        if !canonical_target.starts_with(&canonical_root) {
            return Err("Access outside the shared folder is denied.".to_string());
        }
        Ok((canonical_root, canonical_target))
    } else {
        if let Some(parent) = target.parent() {
            let canonical_parent = std::fs::canonicalize(parent)
                .map_err(|_| "Parent directory does not exist.".to_string())?;
            if !canonical_parent.starts_with(&canonical_root) {
                return Err("Access outside the shared folder is denied.".to_string());
            }
        }
        Ok((canonical_root, target))
    }
}

pub struct ResolvedPath {
    pub mount_index: usize,
    pub root: PathBuf,
    pub target: PathBuf,
    /// Path below the mount root (mount name stripped).
    pub rel: PathBuf,
}

/// Splits a client path into `(mount index, path below the mount)`. With a
/// single mount every path is relative to it, so existing links keep working.
fn split_mount_path(mounts: &[VirtualMount], raw: &str) -> Result<(usize, String), String> {
    let clean = sanitize_subpath(raw)
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .replace('\\', "/");
    if mounts.len() <= 1 {
        return Ok((0, clean));
    }
    if clean.is_empty() {
        return Ok((0, String::new()));
    }
    let (first, rest) = match clean.split_once('/') {
        Some((first, rest)) => (first, rest.to_string()),
        None => (clean.as_str(), String::new()),
    };
    let index = mounts
        .iter()
        .position(|m| m.name == first)
        .ok_or_else(|| format!("Unknown shared folder \"{}\".", first))?;
    Ok((index, rest))
}

pub(crate) fn resolve_virtual_path(
    mounts: &[VirtualMount],
    raw: &str,
) -> Result<ResolvedPath, String> {
    let (mount_index, sub) = split_mount_path(mounts, raw)?;
    let mount = mounts
        .get(mount_index)
        .ok_or_else(|| "Shared folder is not configured.".to_string())?;
    let (root, target) = resolve_safe_path(&mount.path, &sub)?;
    let rel = sanitize_subpath(&sub)
        .map_err(|e| e.to_string())?;
    Ok(ResolvedPath {
        mount_index,
        root,
        target,
        rel,
    })
}

/// Board title shown in the web sidebar: the folder name of a single mount,
/// or the product name when several folders are mounted.
fn board_root_name(mounts: &[VirtualMount]) -> String {
    if mounts.len() > 1 {
        return "xshared".to_string();
    }
    mounts
        .first()
        .map(|m| m.name.clone())
        .unwrap_or_else(|| "xshared".to_string())
}

/// Turns a path below a mount into the client-visible path, prefixed with the
/// mount name when the board exposes more than one folder.
fn virtual_path(mounts: &[VirtualMount], mount_index: usize, rel: &str) -> String {
    let rel = rel.trim_matches('/');
    if mounts.len() <= 1 {
        return rel.to_string();
    }
    let name = mounts
        .get(mount_index)
        .map(|m| m.name.as_str())
        .unwrap_or_default();
    if rel.is_empty() {
        name.to_string()
    } else {
        format!("{}/{}", name, rel)
    }
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Deserialize)]
struct LoginRequest {
    password: String,
}

async fn api_login(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<LoginRequest>,
) -> Response {
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return forbidden_access_mode_response("Your device IP has been blocked by the host.");
    }
    if let Some(retry_after) = state.login_retry_after(&ip, Instant::now()) {
        return login_rate_limited_response(retry_after);
    }
    let ua = extract_user_agent(&headers);
    let expected = {
        let cfg = state.config.read().unwrap();
        cfg.password.clone().unwrap_or_default()
    };

    if expected.is_empty() || constant_time_eq(payload.password.as_bytes(), expected.as_bytes()) {
        state.clear_login_failures(&ip);
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        if let Ok(mut sessions) = state.sessions.write() {
            if sessions.len() >= 128 {
                sessions.clear();
            }
            sessions.insert(token.clone());
        }
        state.touch_client(&ip, &ua, Some(&token), 0);
        state.push_log(
            "AUTH",
            format!(
                "Browser session authenticated ({} · {})",
                ip,
                parse_user_agent_label(&ua)
            ),
        );
        let cookie = format!(
            "xshared_session={}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=86400",
            token
        );
        (
            StatusCode::OK,
            [(header::SET_COOKIE, cookie)],
            Json(serde_json::json!({ "ok": true })),
        )
            .into_response()
    } else {
        let failures = state.record_login_failure(&ip, Instant::now());
        state.push_log("AUTH-FAIL", format!("Invalid password attempt from {}", ip));
        if failures >= LOGIN_MAX_FAILURES {
            let retry_after = state.login_retry_after(&ip, Instant::now()).unwrap_or(1);
            return login_rate_limited_response(retry_after);
        }
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        let remaining = LOGIN_MAX_FAILURES.saturating_sub(failures);
        (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": "Invalid password.",
                "attempts_remaining": remaining
            })),
        )
            .into_response()
    }
}

fn login_rate_limited_response(retry_after: u64) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [
            (header::RETRY_AFTER, retry_after.to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        Json(serde_json::json!({
            "error": "Too many failed password attempts. Try again later.",
            "retry_after_secs": retry_after
        })),
    )
        .into_response()
}

async fn api_logout(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if let Some(token) = extract_session_token(&headers) {
        if let Ok(mut sessions) = state.sessions.write() {
            sessions.remove(&token);
        }
    }
    state.push_log("AUTH", "Browser session signed out");
    let cookie = "xshared_session=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0";
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct RevokeSessionRequest {
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    ip: String,
    #[serde(default)]
    block_ip: bool,
    #[serde(default)]
    unblock: bool,
}

async fn api_sessions(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    let clients = state.snapshot_clients();
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "clients": clients
        })),
    )
        .into_response()
}

async fn api_revoke_session(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<RevokeSessionRequest>,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    if payload.unblock && !payload.ip.trim().is_empty() {
        state.unblock_client_ip(payload.ip.trim());
        return (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "unblocked": payload.ip.trim() })),
        )
            .into_response();
    }
    let cid = payload.client_id.trim();
    if cid.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "client_id is required." })),
        )
            .into_response();
    }
    let revoked = state.revoke_client(cid, payload.block_ip);
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": revoked,
            "client_id": cid,
            "blocked": payload.block_ip
        })),
    )
        .into_response()
}

/// One message in the LAN clipboard feed.
#[derive(Clone, Serialize)]
pub struct ClipboardEntry {
    pub id: String,
    pub text: String,
    pub sender: String,
    pub created_at: String,
    pub pinned: bool,
}

#[derive(Serialize)]
struct ClipboardPayloadDto {
    text: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct ClipboardUpdateRequest {
    text: String,
}

fn forbidden_access_mode_response(msg: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(serde_json::json!({
            "error": msg
        })),
    )
        .into_response()
}

async fn api_get_clipboard(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    let access_mode = state
        .config
        .read()
        .map(|c| c.access_mode)
        .unwrap_or_default();
    if access_mode == AccessMode::DropBox {
        return forbidden_access_mode_response(
            "Scratchpad viewing is disabled in Drop-Box (upload-only) mode.",
        );
    }
    let (text, updated_at) = state.get_clipboard_snapshot();
    (
        StatusCode::OK,
        Json(ClipboardPayloadDto { text, updated_at }),
    )
        .into_response()
}

async fn api_post_clipboard(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<ClipboardUpdateRequest>,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    let access_mode = state
        .config
        .read()
        .map(|c| c.access_mode)
        .unwrap_or_default();
    if access_mode == AccessMode::ReadOnly {
        return forbidden_access_mode_response(
            "Scratchpad editing is disabled in Read-Only mode.",
        );
    }
    if access_mode == AccessMode::DropBox {
        return forbidden_access_mode_response(
            "Scratchpad is disabled in Drop-Box (upload-only) mode.",
        );
    }
    let sender = clipboard_sender_label(&headers);
    let (text, updated_at) = state.update_clipboard_text_from(&payload.text, &sender);
    (
        StatusCode::OK,
        Json(ClipboardPayloadDto { text, updated_at }),
    )
        .into_response()
}

fn clipboard_access_guard(state: &SharedServerState, write: bool) -> Result<(), Response> {
    let access_mode = state
        .config
        .read()
        .map(|c| c.access_mode)
        .unwrap_or_default();
    if write && access_mode == AccessMode::ReadOnly {
        return Err(forbidden_access_mode_response(
            "Clipboard posting is disabled in Read-Only mode.",
        ));
    }
    if access_mode == AccessMode::DropBox {
        return Err(forbidden_access_mode_response(
            "Clipboard is disabled in Drop-Box (upload-only) mode.",
        ));
    }
    Ok(())
}

fn clipboard_sender_label(headers: &HeaderMap) -> String {
    let ua = extract_user_agent(headers);
    if ua.trim().is_empty() {
        "Host".to_string()
    } else {
        parse_user_agent_label(&ua)
    }
}

async fn api_clipboard_history(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    if let Err(resp) = clipboard_access_guard(&state, false) {
        return resp;
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({ "items": state.clipboard_history_snapshot() })),
    )
        .into_response()
}

async fn api_clipboard_history_append(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<ClipboardUpdateRequest>,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    if let Err(resp) = clipboard_access_guard(&state, true) {
        return resp;
    }
    let sender = clipboard_sender_label(&headers);
    let (text, updated_at) = state.update_clipboard_text_from(&payload.text, &sender);
    (
        StatusCode::OK,
        Json(ClipboardPayloadDto { text, updated_at }),
    )
        .into_response()
}

#[derive(Deserialize)]
struct ClipboardPinRequest {
    id: String,
    #[serde(default)]
    pinned: bool,
}

async fn api_clipboard_history_pin(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<ClipboardPinRequest>,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    if let Err(resp) = clipboard_access_guard(&state, true) {
        return resp;
    }
    if !state.set_clipboard_pinned(&payload.id, payload.pinned) {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Clipboard item not found." })),
        )
            .into_response();
    }
    (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response()
}

async fn api_clipboard_history_clear(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    if let Err(resp) = clipboard_access_guard(&state, true) {
        return resp;
    }
    state.clear_clipboard_history();
    (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response()
}

#[derive(Deserialize)]
struct PathQuery {
    #[serde(default)]
    path: String,
}

#[derive(Serialize)]
struct FileEntryDto {
    name: String,
    rel_path: String,
    is_dir: bool,
    size: u64,
    modified_unix: u64,
}

#[derive(Serialize)]
struct ListResponseDto {
    root_name: String,
    current_path: String,
    password_enabled: bool,
    access_mode: String,
    allow_delete: bool,
    trash_enabled: bool,
    upload_conflict: String,
    free_disk_bytes: Option<u64>,
    tunnel_url: Option<String>,
    lan_url: String,
    mdns_url: String,
    entries: Vec<FileEntryDto>,
}

async fn api_list(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return blocked_client_json_response();
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let (mounts, port, password_enabled, access_mode, allow_delete, trash_enabled, upload_conflict) = {
        let cfg = state.config.read().unwrap();
        (
            cfg.mounts.clone(),
            cfg.port,
            cfg.password.as_ref().map(|p| !p.is_empty()).unwrap_or(false),
            cfg.access_mode,
            cfg.allow_delete && cfg.access_mode == AccessMode::ReadWrite,
            cfg.trash_enabled && cfg.access_mode == AccessMode::ReadWrite,
            cfg.upload_conflict,
        )
    };
    let active_ip = state.advertised_ip();
    let root_name = board_root_name(&mounts);
    let clean_current = sanitize_subpath(&query.path)
        .unwrap_or_default()
        .to_string_lossy()
        .replace('\\', "/");

    let mut entries = Vec::new();
    let free_disk_bytes;
    if mounts.len() > 1 && clean_current.trim_matches('/').is_empty() {
        // Virtual root: every mount is a top-level folder.
        free_disk_bytes = available_disk_bytes(&mounts[0].path);
        if access_mode != AccessMode::DropBox {
            entries = mounts
                .iter()
                .map(|mount| FileEntryDto {
                    name: mount.name.clone(),
                    rel_path: mount.name.clone(),
                    is_dir: true,
                    size: 0,
                    modified_unix: std::fs::symlink_metadata(&mount.path)
                        .ok()
                        .and_then(|meta| meta.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                })
                .collect();
        }
    } else {
        let resolved = match resolve_virtual_path(&mounts, &query.path) {
            Ok(resolved) => resolved,
            Err(msg) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": msg })),
                )
                    .into_response()
            }
        };
        if !resolved.target.exists() || !resolved.target.is_dir() {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": "Directory not found." })),
            )
                .into_response();
        }
        free_disk_bytes = available_disk_bytes(&resolved.target);

        if access_mode != AccessMode::DropBox {
            let read_dir = match std::fs::read_dir(&resolved.target) {
                Ok(rd) => rd,
                Err(e) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(serde_json::json!({ "error": format!("Failed to read directory: {}", e) })),
                    )
                        .into_response()
                }
            };

            for item in read_dir.flatten() {
                let file_name = item.file_name().to_string_lossy().to_string();
                if file_name == ".DS_Store" || is_reserved_entry(&file_name) {
                    continue;
                }
                let sym_meta = match std::fs::symlink_metadata(item.path()) {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                if sym_meta.file_type().is_symlink() {
                    continue;
                }
                let is_dir = sym_meta.is_dir();
                let size = if is_dir { 0 } else { sym_meta.len() };
                let modified_unix = sym_meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);

                let full_path = item.path();
                let rel_path = virtual_path(
                    &mounts,
                    resolved.mount_index,
                    &full_path
                        .strip_prefix(&resolved.root)
                        .unwrap_or(&full_path)
                        .to_string_lossy(),
                );

                entries.push(FileEntryDto {
                    name: file_name,
                    rel_path,
                    is_dir,
                    size,
                    modified_unix,
                });
            }
        }
    }

    entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });

    let tunnel_url = state.get_tunnel_url();
    let lan_url = format!("https://{}:{}", active_ip, port);
    let mdns_url = format!("https://xshared.local:{}", port);

    (
        StatusCode::OK,
        Json(ListResponseDto {
            root_name,
            current_path: clean_current,
            password_enabled,
            access_mode: access_mode.as_code().to_string(),
            allow_delete,
            trash_enabled,
            upload_conflict: upload_conflict.as_code().to_string(),
            free_disk_bytes,
            tunnel_url,
            lan_url,
            mdns_url,
            entries,
        }),
    )
        .into_response()
}

/// Caps for `/api/search`. Depth counts nested folders below the requested
/// starting folder; MAX_SEARCH_ENTRIES bounds total entries visited so a huge
/// tree cannot stall the host.
const MAX_SEARCH_QUERY_CHARS: usize = 256;
const MAX_SEARCH_DEPTH: usize = 8;
const MAX_SEARCH_ENTRIES: usize = 5_000;
const MAX_SEARCH_RESULTS: usize = 200;

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    path: String,
}

#[derive(Serialize)]
struct SearchResponseDto {
    query: String,
    current_path: String,
    truncated: bool,
    entries: Vec<FileEntryDto>,
}

/// Recursive name search below `start`. Never follows symlinks, never leaves
/// `canonical_root`, and stops at the depth, entry and result caps.
fn search_entries(
    canonical_root: &Path,
    start: &Path,
    needle: &str,
    max_depth: usize,
    max_entries: usize,
    max_results: usize,
) -> (Vec<FileEntryDto>, bool) {
    let mut results = Vec::new();
    let mut visited = 0usize;
    let mut truncated = false;
    let mut stack: Vec<(PathBuf, usize)> = vec![(start.to_path_buf(), 0)];

    while let Some((dir, depth)) = stack.pop() {
        let read_dir = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for item in read_dir.flatten() {
            if visited >= max_entries {
                truncated = true;
                break;
            }
            visited += 1;

            let name = item.file_name().to_string_lossy().to_string();
            if name == ".DS_Store" || is_reserved_entry(&name) {
                continue;
            }
            let full_path = item.path();
            let sym_meta = match std::fs::symlink_metadata(&full_path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if sym_meta.file_type().is_symlink() {
                continue;
            }
            if !full_path.starts_with(canonical_root) {
                continue;
            }

            let is_dir = sym_meta.is_dir();
            if name.to_lowercase().contains(needle) {
                if results.len() >= max_results {
                    truncated = true;
                } else {
                    results.push(FileEntryDto {
                        name: name.clone(),
                        rel_path: full_path
                            .strip_prefix(canonical_root)
                            .unwrap_or(&full_path)
                            .to_string_lossy()
                            .replace('\\', "/"),
                        is_dir,
                        size: if is_dir { 0 } else { sym_meta.len() },
                        modified_unix: sym_meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_secs())
                            .unwrap_or(0),
                    });
                }
            }

            if is_dir && depth < max_depth {
                stack.push((full_path, depth + 1));
            }
        }
        if truncated {
            break;
        }
    }

    results.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.rel_path.to_lowercase().cmp(&b.rel_path.to_lowercase()),
    });
    (results, truncated)
}

async fn api_search(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> Response {
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return blocked_client_json_response();
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let (mounts, access_mode) = {
        let cfg = state.config.read().unwrap();
        (cfg.mounts.clone(), cfg.access_mode)
    };
    // drop_box only accepts uploads, so it must not reveal the tree.
    if access_mode == AccessMode::DropBox {
        return forbidden_access_mode_response("Search is not available in upload-only mode.");
    }

    let clean_current = sanitize_subpath(&query.path)
        .unwrap_or_default()
        .to_string_lossy()
        .replace('\\', "/");

    let needle = query.q.trim().to_lowercase();
    if needle.is_empty() || needle.chars().count() > MAX_SEARCH_QUERY_CHARS {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Search query must be 1 to 256 characters." })),
        )
            .into_response();
    }

    let mut entries = Vec::new();
    let mut truncated = false;
    let search_scopes: Vec<(usize, ResolvedPath)> =
        if mounts.len() > 1 && clean_current.trim_matches('/').is_empty() {
            // Virtual root: search every mounted folder.
            mounts
                .iter()
                .enumerate()
                .filter_map(|(index, mount)| {
                    resolve_virtual_path(&mounts, &mount.name)
                        .ok()
                        .map(|resolved| (index, resolved))
                })
                .collect()
        } else {
            match resolve_virtual_path(&mounts, &query.path) {
                Ok(resolved) => vec![(resolved.mount_index, resolved)],
                Err(msg) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(serde_json::json!({ "error": msg })),
                    )
                        .into_response()
                }
            }
        };

    for (_, resolved) in &search_scopes {
        if !resolved.target.exists() || !resolved.target.is_dir() {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": "Directory not found." })),
            )
                .into_response();
        }
    }

    for (mount_index, resolved) in &search_scopes {
        let (mut found, hit_cap) = search_entries(
            &resolved.root,
            &resolved.target,
            &needle,
            MAX_SEARCH_DEPTH,
            MAX_SEARCH_ENTRIES,
            MAX_SEARCH_RESULTS.saturating_sub(entries.len()),
        );
        for entry in &mut found {
            entry.rel_path = virtual_path(&mounts, *mount_index, &entry.rel_path);
        }
        truncated |= hit_cap;
        entries.extend(found);
        if entries.len() >= MAX_SEARCH_RESULTS {
            truncated = true;
            break;
        }
    }

    (
        StatusCode::OK,
        Json(SearchResponseDto {
            query: needle,
            current_path: clean_current,
            truncated,
            entries,
        }),
    )
        .into_response()
}

fn insufficient_storage_response() -> Response {
    (
        StatusCode::INSUFFICIENT_STORAGE,
        Json(serde_json::json!({
            "error": "Insufficient disk space on host"
        })),
    )
        .into_response()
}

fn sanitize_upload_rel_path(raw: &str) -> Result<Vec<String>, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Empty upload path is not allowed.");
    }
    if trimmed.chars().any(|c| c == '\0' || c.is_control()) {
        return Err("Upload path contains control characters.");
    }
    let segments: Vec<&str> = trimmed.split(['/', '\\']).collect();
    if segments.is_empty() {
        return Err("Invalid upload path.");
    }
    let mut clean = Vec::with_capacity(segments.len());
    for seg in segments {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err("Invalid relative path segment in upload.");
        }
        if seg.contains(':') {
            return Err("Invalid character in upload path segment.");
        }
        clean.push(seg.to_string());
    }
    Ok(clean)
}

/// Validates an upload's relative name, creates its parent folders and proves
/// the parent still lives inside the shared root. `None` means the name is
/// ignored (`.DS_Store`). Returns the canonical parent, the safe file name and
/// the folder segments below it.
async fn prepare_upload_destination(
    canonical_base: &Path,
    target_dir: &Path,
    raw_name: &str,
) -> Result<Option<(PathBuf, String, Vec<String>)>, Response> {
    let segments = match sanitize_upload_rel_path(raw_name) {
        Ok(s) => s,
        Err(msg) => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response());
        }
    };

    let safe_name = match segments.last() {
        Some(n) if n != ".DS_Store" => n.clone(),
        _ => return Ok(None),
    };

    let dir_segments = segments[..segments.len() - 1].to_vec();
    let mut parent_dir = target_dir.to_path_buf();
    for seg in &dir_segments {
        parent_dir.push(seg);
        if let Ok(sym_meta) = std::fs::symlink_metadata(&parent_dir) {
            if sym_meta.file_type().is_symlink() {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(serde_json::json!({
                        "error": "Refusing to upload through symbolic links."
                    })),
                )
                    .into_response());
            }
            if !sym_meta.is_dir() {
                return Err((
                    StatusCode::CONFLICT,
                    Json(serde_json::json!({
                        "error": "A file already exists where a folder path was requested."
                    })),
                )
                    .into_response());
            }
        }
    }

    if !dir_segments.is_empty() {
        if let Err(e) = tokio::fs::create_dir_all(&parent_dir).await {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "error": format!("Failed to create upload directory: {}", e)
                })),
            )
                .into_response());
        }
    }

    let canonical_parent = match parent_dir.canonicalize() {
        Ok(p) => p,
        Err(e) => {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "error": format!("Failed to verify destination folder: {}", e)
                })),
            )
                .into_response());
        }
    };

    if !canonical_parent.starts_with(canonical_base) || !canonical_parent.starts_with(target_dir) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "Access outside the shared folder is denied."
            })),
        )
            .into_response());
    }

    // Re-verify ancestor components with symlink_metadata after create_dir_all
    let mut verify_cursor = target_dir.to_path_buf();
    for seg in &dir_segments {
        verify_cursor.push(seg);
        match std::fs::symlink_metadata(&verify_cursor) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(serde_json::json!({
                        "error": "Invalid directory component detected."
                    })),
                )
                    .into_response());
            }
            Ok(_) => {}
            Err(_) => {
                return Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "error": "Failed to verify upload directory component."
                    })),
                )
                    .into_response());
            }
        }
    }

    Ok(Some((canonical_parent, safe_name, dir_segments)))
}

async fn api_upload(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
    mut multipart: Multipart,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let (mounts, access_mode, upload_conflict) = {
        let cfg = state.config.read().unwrap();
        (cfg.mounts.clone(), cfg.access_mode, cfg.upload_conflict)
    };
    if access_mode == AccessMode::ReadOnly {
        return forbidden_access_mode_response("File uploads are disabled in Read-Only mode.");
    }
    if mounts.len() > 1
        && sanitize_subpath(&query.path)
            .map(|p| p.as_os_str().is_empty())
            .unwrap_or(false)
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "Open a shared folder before uploading."
            })),
        )
            .into_response();
    }
    let (canonical_base, target_dir) = match resolve_virtual_path(&mounts, &query.path) {
        Ok(resolved) => (resolved.root, resolved.target),
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };

    if !target_dir.exists() || !target_dir.is_dir() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Target upload folder not found." })),
        )
            .into_response();
    }

    let explicit_content_len = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);

    if let Some(free) = available_disk_bytes(&target_dir) {
        if free < DISK_SAFETY_MARGIN_BYTES
            || free.saturating_sub(explicit_content_len) < DISK_SAFETY_MARGIN_BYTES
        {
            return insufficient_storage_response();
        }
    }

    if let Ok(sym_meta) = std::fs::symlink_metadata(&target_dir) {
        if sym_meta.file_type().is_symlink() {
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": "Refusing to traverse symbolic links." })),
            )
                .into_response();
        }
    }

    let client_id = state.touch_client(
        &extract_client_ip(&headers),
        &extract_user_agent(&headers),
        extract_session_token(&headers).as_deref(),
        0,
    );
    let mut saved_files = Vec::new();
    let mut pending_rel_path: Option<String> = None;

    while let Ok(Some(mut field)) = multipart.next_field().await {
        let field_name = field.name().unwrap_or("").to_string();
        if (field_name == "rel_path" || field_name == "relative_path") && field.file_name().is_none() {
            if let Ok(val) = field.text().await {
                let t = val.trim().to_string();
                if !t.is_empty() {
                    pending_rel_path = Some(t);
                }
            }
            continue;
        }

        let raw_name = match pending_rel_path.take().or_else(|| {
            field
                .file_name()
                .filter(|n| !n.trim().is_empty())
                .map(|n| n.trim().to_string())
        }) {
            Some(n) => n,
            None => continue,
        };

        if let Some(free) = available_disk_bytes(&target_dir) {
            if free < DISK_SAFETY_MARGIN_BYTES {
                return insufficient_storage_response();
            }
        }

        let (canonical_parent, safe_name, dir_segments) =
            match prepare_upload_destination(&canonical_base, &target_dir, &raw_name).await {
                Ok(Some(prepared)) => prepared,
                Ok(None) => continue,
                Err(resp) => return resp,
            };

        let dest_path =
            match resolve_conflict_destination(&canonical_parent, &safe_name, upload_conflict) {
                Ok(Some(path)) => path,
                Ok(None) => continue,
                Err(resp) => return resp,
            };
        let final_file_name = dest_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let final_rel_display = if dir_segments.is_empty() {
            final_file_name.clone()
        } else {
            format!("{}/{}", dir_segments.join("/"), final_file_name)
        };

        let mut file = match tokio::fs::File::create(&dest_path).await {
            Ok(f) => f,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "error": format!("Failed to save file {}: {}", final_rel_display, e)
                    })),
                )
                    .into_response()
            }
        };

        let mut total_bytes: u64 = 0;
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => {
                    let len = chunk.len() as u64;
                    if let Some(free) = available_disk_bytes(&target_dir) {
                        if free.saturating_sub(len) < DISK_SAFETY_MARGIN_BYTES {
                            drop(file);
                            let _ = tokio::fs::remove_file(&dest_path).await;
                            return insufficient_storage_response();
                        }
                    }
                    total_bytes += len;
                    state.add_uploaded_bytes(len);
                    state.add_client_uploaded_bytes(&client_id, len);
                    state.throttle_bytes(chunk.len()).await;
                    if let Err(e) = file.write_all(&chunk).await {
                        drop(file);
                        let _ = tokio::fs::remove_file(&dest_path).await;
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(serde_json::json!({
                                "error": format!("Failed to write file {}: {}", final_rel_display, e)
                            })),
                        )
                            .into_response();
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    drop(file);
                    let _ = tokio::fs::remove_file(&dest_path).await;
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(serde_json::json!({
                            "error": format!("Upload stream interrupted for {}: {}", final_rel_display, e)
                        })),
                    )
                        .into_response();
                }
            }
        }

        let _ = file.flush().await;
        state.push_log(
            "UPLOAD",
            format!("{} ({} bytes)", final_rel_display, total_bytes),
        );
        saved_files.push(final_rel_display);
    }

    if saved_files.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "No valid files received." })),
        )
            .into_response();
    }

    let clean_dir = sanitize_subpath(&query.path)
        .unwrap_or_default()
        .to_string_lossy()
        .replace('\\', "/");
    state.broadcast_fs_change("upload", &clean_dir);

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "uploaded": saved_files
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct UploadInitRequest {
    upload_id: String,
    path: String,
    name: String,
    #[serde(default)]
    size: u64,
    /// Per-upload override of the host conflict policy.
    #[serde(default)]
    conflict: Option<String>,
}

#[derive(Deserialize)]
struct UploadChunkQuery {
    id: String,
    offset: u64,
    #[serde(default)]
    checksum: Option<String>,
}

#[derive(Deserialize)]
struct UploadIdQuery {
    id: String,
}

fn upload_error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({ "error": message.into() }))).into_response()
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Starts or resumes a chunked upload. The client owns the id, so sending the
/// same id again returns the byte offset already on disk.
async fn api_upload_init(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<UploadInitRequest>,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    state.prune_upload_sessions();

    let upload_id = match Uuid::parse_str(payload.upload_id.trim()) {
        Ok(id) => id.simple().to_string(),
        Err(_) => return upload_error(StatusCode::BAD_REQUEST, "Invalid upload id."),
    };

    let (mounts, access_mode, default_conflict) = {
        let cfg = state.config.read().unwrap();
        (cfg.mounts.clone(), cfg.access_mode, cfg.upload_conflict)
    };
    if access_mode == AccessMode::ReadOnly {
        return forbidden_access_mode_response("File uploads are disabled in Read-Only mode.");
    }
    if mounts.len() > 1
        && sanitize_subpath(&payload.path)
            .map(|p| p.as_os_str().is_empty())
            .unwrap_or(false)
    {
        return upload_error(
            StatusCode::BAD_REQUEST,
            "Open a shared folder before uploading.",
        );
    }

    let (canonical_base, target_dir) = match resolve_virtual_path(&mounts, &payload.path) {
        Ok(resolved) => (resolved.root, resolved.target),
        Err(msg) => return upload_error(StatusCode::BAD_REQUEST, msg),
    };
    if !target_dir.exists() || !target_dir.is_dir() {
        return upload_error(StatusCode::NOT_FOUND, "Target upload folder not found.");
    }
    if let Ok(sym_meta) = std::fs::symlink_metadata(&target_dir) {
        if sym_meta.file_type().is_symlink() {
            return upload_error(
                StatusCode::FORBIDDEN,
                "Refusing to traverse symbolic links.",
            );
        }
    }

    // Resume an id the client kept across reloads or a dropped connection.
    let existing = state
        .upload_sessions
        .read()
        .ok()
        .and_then(|map| map.get(&upload_id).cloned());
    if let Some(session) = existing {
        if session.partial_path.exists() && session.size == payload.size {
            let offset = session.received.load(Ordering::Relaxed);
            return (
                StatusCode::OK,
                Json(serde_json::json!({
                    "upload_id": upload_id,
                    "offset": offset,
                    "chunk_size": MAX_UPLOAD_CHUNK_BYTES
                })),
            )
                .into_response();
        }
        if let Ok(mut map) = state.upload_sessions.write() {
            map.remove(&upload_id);
        }
        let _ = tokio::fs::remove_file(&session.partial_path).await;
    }

    let (canonical_parent, file_name, _dir_segments) =
        match prepare_upload_destination(&canonical_base, &target_dir, &payload.name).await {
            Ok(Some(prepared)) => prepared,
            Ok(None) => return upload_error(StatusCode::BAD_REQUEST, "Invalid file name."),
            Err(resp) => return resp,
        };

    if let Some(free) = available_disk_bytes(&target_dir) {
        if free < DISK_SAFETY_MARGIN_BYTES
            || free.saturating_sub(payload.size) < DISK_SAFETY_MARGIN_BYTES
        {
            return insufficient_storage_response();
        }
    }

    let partial_path = canonical_parent.join(format!(".xshared-upload-{}.part", upload_id));
    let offset = match tokio::fs::metadata(&partial_path).await {
        Ok(meta) if meta.is_file() && meta.len() <= payload.size => meta.len(),
        _ => {
            if let Err(e) = tokio::fs::File::create(&partial_path).await {
                return upload_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to prepare upload: {}", e),
                );
            }
            0
        }
    };

    let rel_dir = sanitize_subpath(&payload.path)
        .unwrap_or_default()
        .to_string_lossy()
        .replace('\\', "/");
    let session = Arc::new(UploadSession {
        partial_path,
        dest_dir: canonical_parent,
        file_name,
        conflict: payload
            .conflict
            .as_deref()
            .and_then(UploadConflict::from_code)
            .unwrap_or(default_conflict),
        size: payload.size,
        rel_dir,
        received: AtomicU64::new(offset),
        last_activity: std::sync::Mutex::new(Instant::now()),
        lock: tokio::sync::Mutex::new(()),
    });
    if let Ok(mut map) = state.upload_sessions.write() {
        map.insert(upload_id.clone(), session);
    } else {
        return upload_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Upload state is unavailable.",
        );
    }

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "upload_id": upload_id,
            "offset": offset,
            "chunk_size": MAX_UPLOAD_CHUNK_BYTES
        })),
    )
        .into_response()
}

/// Appends one chunk at `offset`. A checksum mismatch or a stale offset writes
/// nothing, and the response tells the client where to continue from.
async fn api_upload_chunk(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<UploadChunkQuery>,
    body: axum::body::Bytes,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    if body.is_empty() {
        return upload_error(StatusCode::BAD_REQUEST, "Empty upload chunk.");
    }
    if body.len() > MAX_UPLOAD_CHUNK_BYTES {
        return upload_error(StatusCode::PAYLOAD_TOO_LARGE, "Upload chunk is too large.");
    }
    if let Some(expected) = query.checksum.as_deref() {
        let expected = expected.trim().to_ascii_lowercase();
        if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
            return upload_error(StatusCode::BAD_REQUEST, "Invalid chunk checksum.");
        }
        let actual = hex_lower(ring::digest::digest(&ring::digest::SHA256, &body).as_ref());
        if actual != expected {
            return upload_error(StatusCode::BAD_REQUEST, "Chunk checksum mismatch.");
        }
    }

    let session = state
        .upload_sessions
        .read()
        .ok()
        .and_then(|map| map.get(&query.id).cloned());
    let Some(session) = session else {
        return upload_error(StatusCode::NOT_FOUND, "Upload session expired.");
    };

    let _guard = session.lock.lock().await;
    let received = session.received.load(Ordering::Relaxed);
    if query.offset != received {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "Offset does not match the uploaded prefix.",
                "offset": received
            })),
        )
            .into_response();
    }
    if session.size > 0 && received + body.len() as u64 > session.size {
        return upload_error(StatusCode::BAD_REQUEST, "Chunk exceeds the declared file size.");
    }

    let mut file = match tokio::fs::OpenOptions::new()
        .append(true)
        .open(&session.partial_path)
        .await
    {
        Ok(f) => f,
        Err(e) => {
            return upload_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to open partial upload: {}", e),
            )
        }
    };
    if let Err(e) = file.write_all(&body).await {
        return upload_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to write upload chunk: {}", e),
        );
    }
    let _ = file.flush().await;

    let written = body.len() as u64;
    let next_offset = received + written;
    session.received.store(next_offset, Ordering::Relaxed);
    if let Ok(mut last) = session.last_activity.lock() {
        *last = Instant::now();
    }
    let client_id = state.touch_client(
        &extract_client_ip(&headers),
        &extract_user_agent(&headers),
        extract_session_token(&headers).as_deref(),
        0,
    );
    state.add_uploaded_bytes(written);
    state.add_client_uploaded_bytes(&client_id, written);
    state.throttle_bytes(body.len()).await;

    (
        StatusCode::OK,
        Json(serde_json::json!({ "offset": next_offset })),
    )
        .into_response()
}

/// Finishes an upload: waits for the full declared size, then moves the
/// partial file into place under a non-clobbering name.
async fn api_upload_complete(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<UploadIdQuery>,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let session = state
        .upload_sessions
        .read()
        .ok()
        .and_then(|map| map.get(&query.id).cloned());
    let Some(session) = session else {
        return upload_error(StatusCode::NOT_FOUND, "Upload session expired.");
    };

    let _guard = session.lock.lock().await;
    let received = session.received.load(Ordering::Relaxed);
    if received != session.size {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "Upload is not complete.",
                "offset": received
            })),
        )
            .into_response();
    }
    if let Ok(file) = tokio::fs::OpenOptions::new()
        .append(true)
        .open(&session.partial_path)
        .await
    {
        let _ = file.sync_all().await;
    }

    let dest_path = match resolve_conflict_destination(
        &session.dest_dir,
        &session.file_name,
        session.conflict,
    ) {
        Ok(Some(path)) => path,
        Ok(None) => {
            let _ = tokio::fs::remove_file(&session.partial_path).await;
            if let Ok(mut map) = state.upload_sessions.write() {
                map.remove(&query.id);
            }
            state.push_log(
                "UPLOAD",
                format!("Skipped {} (name already exists)", session.file_name),
            );
            return (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "skipped": true,
                    "name": session.file_name,
                    "size": 0
                })),
            )
                .into_response();
        }
        Err(resp) => return resp,
    };
    // Windows rename cannot replace an existing file, so Overwrite clears it first.
    #[cfg(windows)]
    if session.conflict == UploadConflict::Overwrite && dest_path.exists() {
        let _ = tokio::fs::remove_file(&dest_path).await;
    }
    if let Err(e) = tokio::fs::rename(&session.partial_path, &dest_path).await {
        return upload_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to finish upload: {}", e),
        );
    }
    if let Ok(mut map) = state.upload_sessions.write() {
        map.remove(&query.id);
    }

    let final_name = dest_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    state.push_log("UPLOAD", format!("{} ({} bytes)", final_name, received));
    state.broadcast_fs_change("upload", &session.rel_dir);

    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "name": final_name, "size": received })),
    )
        .into_response()
}

fn unique_destination_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }

    let stem = Path::new(filename)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| filename.to_string());
    let ext = Path::new(filename)
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();

    for idx in 1..10_000 {
        let numbered = dir.join(format!("{}-{}{}", stem, idx, ext));
        if !numbered.exists() {
            return numbered;
        }
    }
    dir.join(format!("{}-{}", Uuid::new_v4(), filename))
}

/// Picks the final upload path for a filename clash. `Ok(None)` means the
/// caller should skip this file and leave the existing one untouched.
fn resolve_conflict_destination(
    parent: &Path,
    file_name: &str,
    policy: UploadConflict,
) -> Result<Option<PathBuf>, Response> {
    let candidate = parent.join(file_name);
    match std::fs::symlink_metadata(&candidate) {
        Ok(meta) if meta.file_type().is_symlink() => Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "Refusing to overwrite a symbolic link."
            })),
        )
            .into_response()),
        Ok(meta) if meta.is_dir() => Err((
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "A folder already uses that name."
            })),
        )
            .into_response()),
        Ok(_) => Ok(match policy {
            UploadConflict::Rename => Some(unique_destination_path(parent, file_name)),
            UploadConflict::Overwrite => Some(candidate),
            UploadConflict::Skip => None,
        }),
        Err(_) => Ok(Some(candidate)),
    }
}

fn trash_root(server_root: &Path) -> PathBuf {
    server_root.join(TRASH_DIR)
}

fn trash_stamp() -> String {
    Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// Moves one item into the mount's trash folder. The stored name keeps the
/// original relative path (slash and percent escaped) so restore can put the
/// item back where it came from.
fn move_to_trash(server_root: &Path, target: &Path, rel: &Path) -> std::io::Result<PathBuf> {
    let trash = trash_root(server_root);
    std::fs::create_dir_all(&trash)?;
    let encoded = rel
        .to_string_lossy()
        .replace('\\', "/")
        .replace('%', "%25")
        .replace('/', "%2F");
    // Stored name: `YYYYMMDD-HHMMSS-<8 hex>-<escaped rel>`. The id keeps two
    // deletions of the same second apart and makes the later parse unambiguous.
    let id = Uuid::new_v4().simple().to_string();
    let dest = trash.join(format!(
        "{}-{}-{}",
        trash_stamp(),
        &id[..8],
        encoded
    ));
    std::fs::rename(target, &dest)?;
    Ok(dest)
}

/// Splits a stored trash name into the deletion stamp, the id and the escaped
/// original relative path.
fn trash_stored_rel(stored: &str) -> String {
    let bytes = stored.as_bytes();
    let stamped = bytes.len() > 16
        && bytes[8] == b'-'
        && bytes[15] == b'-'
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[9..15].iter().all(u8::is_ascii_digit);
    let rest = if stamped { &stored[16..] } else { stored };
    let rest = match rest.find('-') {
        Some(8) if rest[..8].chars().all(|c| c.is_ascii_hexdigit()) => &rest[9..],
        _ => rest,
    };
    rest.replace("%2F", "/").replace("%25", "%")
}

/// One soft-deleted item as the web and desktop trash views see it.
#[derive(Clone, Serialize)]
pub struct TrashEntry {
    /// Stored file name inside `.xshared-trash`.
    pub name: String,
    /// Original relative path, used by restore.
    pub rel: String,
    pub original: String,
    pub is_dir: bool,
    pub size: u64,
    pub deleted_at: u64,
}

pub fn trash_entries(server_root: &Path) -> Vec<TrashEntry> {
    let trash = trash_root(server_root);
    let mut entries: Vec<TrashEntry> = std::fs::read_dir(&trash)
        .map(|dir| {
            dir.filter_map(|entry| entry.ok())
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let meta = entry.metadata().ok()?;
                    let rel = trash_stored_rel(&name);
                    let original = rel.rsplit('/').next().unwrap_or(&rel).to_string();
                    Some(TrashEntry {
                        name,
                        rel,
                        original,
                        is_dir: meta.is_dir(),
                        size: if meta.is_dir() { 0 } else { meta.len() },
                        deleted_at: meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs())
                            .unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    entries.sort_by(|a, b| b.deleted_at.cmp(&a.deleted_at).then(a.name.cmp(&b.name)));
    entries
}

#[derive(Deserialize)]
struct MkdirRequest {
    path: String,
    name: String,
}

async fn api_mkdir(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<MkdirRequest>,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let (mounts, access_mode) = {
        let cfg = state.config.read().unwrap();
        (cfg.mounts.clone(), cfg.access_mode)
    };
    if access_mode == AccessMode::ReadOnly {
        return forbidden_access_mode_response("Folder creation is disabled in Read-Only mode.");
    }
    if access_mode == AccessMode::DropBox {
        return forbidden_access_mode_response(
            "Folder creation is disabled in Drop-Box (upload-only) mode.",
        );
    }

    let trimmed = payload.name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed == "."
        || trimmed == ".."
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Invalid folder name." })),
        )
            .into_response();
    }

    if mounts.len() > 1
        && sanitize_subpath(&payload.path)
            .map(|p| p.as_os_str().is_empty())
            .unwrap_or(false)
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "Open a shared folder before creating a folder."
            })),
        )
            .into_response();
    }

    let parent_dir = match resolve_virtual_path(&mounts, &payload.path) {
        Ok(resolved) => resolved.target,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };

    let new_dir = parent_dir.join(trimmed);
    if new_dir.exists() {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "A folder with that name already exists." })),
        )
            .into_response();
    }

    if let Err(e) = std::fs::create_dir(&new_dir) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Failed to create folder: {}", e) })),
        )
            .into_response();
    }

    state.push_log("MKDIR", format!("Created folder {}", trimmed));
    let clean_dir = sanitize_subpath(&payload.path)
        .unwrap_or_default()
        .to_string_lossy()
        .replace('\\', "/");
    state.broadcast_fs_change("mkdir", &clean_dir);
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct RenameRequest {
    path: String,
    new_name: String,
}

#[derive(Deserialize)]
struct MoveRequest {
    paths: Vec<String>,
    dest_dir: String,
}

#[derive(Deserialize)]
struct CopyRequest {
    path: String,
    dest_dir: Option<String>,
}

fn validate_entry_name(raw: &str, kind_label: &str) -> Result<String, Response> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed == "."
        || trimmed == ".."
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": format!("Invalid {} name.", kind_label) })),
        )
            .into_response());
    }
    Ok(trimmed.to_string())
}

fn ensure_read_write_host(
    state: &SharedServerState,
    headers: &HeaderMap,
) -> Result<Vec<VirtualMount>, Response> {
    if let Err(resp) = same_origin(headers) {
        return Err(resp);
    }
    if !is_authenticated(state, headers) {
        return Err(unauthorized_response());
    }
    let (mounts, access_mode) = {
        let cfg = state.config.read().unwrap();
        (cfg.mounts.clone(), cfg.access_mode)
    };
    if access_mode == AccessMode::ReadOnly {
        return Err(forbidden_access_mode_response(
            "File modifications are disabled in Read-Only mode.",
        ));
    }
    if access_mode == AccessMode::DropBox {
        return Err(forbidden_access_mode_response(
            "File modifications are disabled in Drop-Box (upload-only) mode.",
        ));
    }
    Ok(mounts)
}

fn resolve_non_symlink_existing(
    mounts: &[VirtualMount],
    raw_subpath: &str,
) -> Result<ResolvedPath, Response> {
    let bad_request = |msg: String| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg })),
        )
            .into_response()
    };
    let resolved = resolve_virtual_path(mounts, raw_subpath).map_err(bad_request)?;
    if resolved.rel.as_os_str().is_empty() {
        return Err(bad_request("Target path cannot be root.".to_string()));
    }
    let raw_target = resolved.root.join(&resolved.rel);
    let meta = std::fs::symlink_metadata(&raw_target).map_err(|_| {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Target item not found." })),
        )
            .into_response()
    })?;
    if meta.file_type().is_symlink() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Symbolic links cannot be modified." })),
        )
            .into_response());
    }
    let canonical_target = std::fs::canonicalize(&raw_target).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": format!("Failed to resolve path: {}", e) })),
        )
            .into_response()
    })?;
    if !canonical_target.starts_with(&resolved.root) || canonical_target == resolved.root {
        return Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Access outside the shared folder is denied." })),
        )
            .into_response());
    }
    Ok(ResolvedPath {
        target: canonical_target,
        ..resolved
    })
}

fn copy_dir_recursive_no_symlinks(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let child_dst = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive_no_symlinks(&entry.path(), &child_dst)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &child_dst)?;
        }
    }
    Ok(())
}

fn next_available_copy_path(dest_dir: &Path, orig_name: &str, is_dir: bool) -> PathBuf {
    let (stem, ext) = if !is_dir {
        match orig_name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s.to_string(), Some(e.to_string())),
            _ => (orig_name.to_string(), None),
        }
    } else {
        (orig_name.to_string(), None)
    };
    for idx in 1..=999usize {
        let candidate_name = if idx == 1 {
            match &ext {
                Some(e) => format!("{} (copy).{}", stem, e),
                None => format!("{} (copy)", stem),
            }
        } else {
            match &ext {
                Some(e) => format!("{} (copy {}).{}", stem, idx, e),
                None => format!("{} (copy {})", stem, idx),
            }
        };
        let candidate = dest_dir.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
    }
    dest_dir.join(format!("{}_{}", orig_name, uuid::Uuid::new_v4().simple()))
}

async fn api_rename(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<RenameRequest>,
) -> Response {
    let mounts = match ensure_read_write_host(&state, &headers) {
        Ok(mounts) => mounts,
        Err(resp) => return resp,
    };
    let new_name = match validate_entry_name(&payload.new_name, "entry") {
        Ok(n) => n,
        Err(resp) => return resp,
    };
    let resolved = match resolve_non_symlink_existing(&mounts, &payload.path) {
        Ok(res) => res,
        Err(resp) => return resp,
    };
    let canonical_target = resolved.target;
    let rel = resolved.rel;
    let Some(parent_dir) = canonical_target.parent() else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Invalid parent directory." })),
        )
            .into_response();
    };
    let dest_path = parent_dir.join(&new_name);
    if dest_path == canonical_target {
        return (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response();
    }
    if dest_path.exists() {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "An item with that name already exists." })),
        )
            .into_response();
    }
    if let Err(e) = std::fs::rename(&canonical_target, &dest_path) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Failed to rename item: {}", e) })),
        )
            .into_response();
    }
    let parent_rel = virtual_path(
        &mounts,
        resolved.mount_index,
        &rel
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default(),
    );
    state.push_log(
        "RENAME",
        format!("Renamed {} -> {}", rel.to_string_lossy(), new_name),
    );
    state.broadcast_fs_change("rename", &parent_rel);
    (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response()
}

async fn api_move(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<MoveRequest>,
) -> Response {
    let mounts = match ensure_read_write_host(&state, &headers) {
        Ok(mounts) => mounts,
        Err(resp) => return resp,
    };
    if payload.paths.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "No items selected to move." })),
        )
            .into_response();
    }
    if mounts.len() > 1
        && sanitize_subpath(&payload.dest_dir)
            .map(|p| p.as_os_str().is_empty())
            .unwrap_or(false)
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "Choose a destination folder inside a shared folder."
            })),
        )
            .into_response();
    }
    let dest_resolved = match resolve_virtual_path(&mounts, &payload.dest_dir) {
        Ok(resolved) => resolved,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };
    let canonical_root = dest_resolved.root.clone();
    let dest_dir = dest_resolved.target.clone();
    let dest_mount_index = dest_resolved.mount_index;
    if !dest_dir.is_dir() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Destination must be an existing folder." })),
        )
            .into_response();
    }
    let dest_rel = sanitize_subpath(&payload.dest_dir)
        .unwrap_or_default()
        .to_string_lossy()
        .replace('\\', "/");

    let mut moved_count = 0usize;
    let mut touched_parents = HashSet::new();
    for raw_src in &payload.paths {
        let resolved = match resolve_non_symlink_existing(&mounts, raw_src) {
            Ok(res) => res,
            Err(resp) => return resp,
        };
        let src_canon = resolved.target;
        if resolved.mount_index != dest_mount_index {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "Moving items between shared folders is not supported."
                })),
            )
                .into_response();
        }
        if src_canon.is_dir() && dest_dir.starts_with(&src_canon) {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "Cannot move a folder into itself or one of its subfolders."
                })),
            )
                .into_response();
        }
        let Some(file_name) = src_canon.file_name() else {
            continue;
        };
        let target_path = dest_dir.join(file_name);
        if target_path == src_canon {
            continue;
        }
        if target_path.exists() {
            return (
                StatusCode::CONFLICT,
                Json(serde_json::json!({
                    "error": format!(
                        "Destination already contains \"{}\".",
                        file_name.to_string_lossy()
                    )
                })),
            )
                .into_response();
        }
        if !target_path.starts_with(&canonical_root) {
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": "Access outside the shared folder is denied." })),
            )
                .into_response();
        }
        if let Err(e) = std::fs::rename(&src_canon, &target_path) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": format!("Failed to move item: {}", e) })),
            )
                .into_response();
        }
        touched_parents.insert(virtual_path(
            &mounts,
            resolved.mount_index,
            &resolved
                .rel
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default(),
        ));
        moved_count += 1;
    }

    state.push_log(
        "MOVE",
        format!(
            "Moved {} item(s) -> /{}",
            moved_count,
            dest_rel
        ),
    );
    for p_rel in touched_parents {
        state.broadcast_fs_change("move", &p_rel);
    }
    state.broadcast_fs_change("move", &dest_rel);
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "moved": moved_count })),
    )
        .into_response()
}

async fn api_copy(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<CopyRequest>,
) -> Response {
    let mounts = match ensure_read_write_host(&state, &headers) {
        Ok(mounts) => mounts,
        Err(resp) => return resp,
    };
    let resolved = match resolve_non_symlink_existing(&mounts, &payload.path) {
        Ok(res) => res,
        Err(resp) => return resp,
    };
    let src_canon = resolved.target;
    let src_rel = resolved.rel;
    let dest_dir_rel = payload.dest_dir.as_deref().unwrap_or_else(|| "");
    let dest_dir = if payload.dest_dir.is_some() {
        match resolve_virtual_path(&mounts, dest_dir_rel) {
            Ok(resolved) if resolved.target.is_dir() => resolved.target,
            Ok(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": "Destination must be an existing folder." })),
                )
                    .into_response()
            }
            Err(msg) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": msg })),
                )
                    .into_response()
            }
        }
    } else {
        src_canon
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| resolved.root.clone())
    };
    if src_canon.is_dir() && dest_dir.starts_with(&src_canon) && dest_dir != src_canon {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Cannot copy a folder into its own subfolder." })),
        )
            .into_response();
    }
    let orig_name = src_canon
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "item".to_string());
    let copy_path = next_available_copy_path(&dest_dir, &orig_name, src_canon.is_dir());
    let copy_res = if src_canon.is_dir() {
        copy_dir_recursive_no_symlinks(&src_canon, &copy_path)
    } else {
        std::fs::copy(&src_canon, &copy_path).map(|_| ())
    };
    if let Err(e) = copy_res {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Failed to duplicate item: {}", e) })),
        )
            .into_response();
    }
    let target_rel = if payload.dest_dir.is_some() {
        sanitize_subpath(dest_dir_rel)
            .unwrap_or_default()
            .to_string_lossy()
            .replace('\\', "/")
    } else {
        virtual_path(
            &mounts,
            resolved.mount_index,
            &src_rel
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default(),
        )
    };
    state.push_log(
        "COPY",
        format!(
            "Duplicated {} -> {}",
            src_rel.to_string_lossy(),
            copy_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        ),
    );
    state.broadcast_fs_change("copy", &target_rel);
    (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response()
}

async fn api_download(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    serve_file_common(state, headers, query.path, true).await
}

async fn api_view(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    serve_file_common(state, headers, query.path, false).await
}

pub(crate) fn escape_svg_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_poster_thumb_svg(is_dir: bool, ext: &str) -> String {
    let upper_ext = if is_dir {
        "DIR".to_string()
    } else if ext.is_empty() {
        "FILE".to_string()
    } else {
        ext.chars().take(6).collect::<String>().to_uppercase()
    };
    let safe_label = escape_svg_text(&upper_ext);

    let (accent, glyph) = if is_dir {
        (
            "#E87D4B",
            r#"<path d="M5 4h4l3 3h7a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-11a2 2 0 0 1 2 -2" />"#,
        )
    } else {
        match ext {
            "mp4" | "mkv" | "mov" | "webm" | "avi" => (
                "#E87D4B",
                r#"<path d="M15 10l4.553 -2.276a1 1 0 0 1 1.447 .894v6.764a1 1 0 0 1 -1.447 .894l-4.553 -2.276v-4" /><path d="M3 6m0 2a2 2 0 0 1 2 -2h8a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-8a2 2 0 0 1 -2 -2z" />"#,
            ),
            "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" => (
                "#D28B4C",
                r#"<path d="M3 17a3 3 0 1 0 6 0a3 3 0 0 0 -6 0" /><path d="M13 17a3 3 0 1 0 6 0a3 3 0 0 0 -6 0" /><path d="M9 17v-13h10v13" /><path d="M9 8h10" />"#,
            ),
            "zip" | "tar" | "gz" | "7z" | "rar" | "bz2" | "xz" => (
                "#C89D54",
                r#"<path d="M6 20.735a2 2 0 0 1 -1 -1.735v-14a2 2 0 0 1 2 -2h7l5 5v11a2 2 0 0 1 -2 2h-1" /><path d="M11 17a2 2 0 0 1 2 2v2a1 1 0 0 1 -1 1h-2a1 1 0 0 1 -1 -1v-2a2 2 0 0 1 2 -2" />"#,
            ),
            "rs" | "js" | "ts" | "tsx" | "jsx" | "py" | "go" | "c" | "cpp" | "h" | "json"
            | "toml" | "yaml" | "yml" | "html" | "css" | "sh" => (
                "#7DAE72",
                r#"<path d="M14 3v4a1 1 0 0 0 1 1h4" /><path d="M17 21h-10a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2h7l5 5v11a2 2 0 0 1 -2 2" /><path d="M10 13l-1 2l1 2" /><path d="M14 13l1 2l-1 2" />"#,
            ),
            _ => (
                "#C9BFB5",
                r#"<path d="M14 3v4a1 1 0 0 0 1 1h4" /><path d="M17 21h-10a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2h7l5 5v11a2 2 0 0 1 -2 2" /><path d="M9 9l1 0" /><path d="M9 13l6 0" /><path d="M9 17l6 0" />"#,
            ),
        }
    };

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 136" width="240" height="136"><rect width="240" height="136" rx="12" fill="#282421"/><g transform="translate(102, 34) scale(1.5)" fill="none" stroke="{accent}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{glyph}</g><rect x="86" y="92" width="68" height="22" rx="6" fill="#1F1C1A"/><text x="120" y="107" text-anchor="middle" fill="{accent}" font-family="system-ui, -apple-system, sans-serif" font-size="11" font-weight="600">{label}</text></svg>"##,
        accent = accent,
        glyph = glyph,
        label = safe_label
    )
}

/// Decodes one raster image and returns a JPEG thumbnail, or `None` when the
/// file is not a decodable image (the caller then serves the original bytes).
fn render_image_thumb(path: &Path) -> Option<Vec<u8>> {
    let image = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let thumb = image.thumbnail(THUMB_MAX_EDGE, THUMB_MAX_EDGE);
    let mut out = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80);
    thumb.write_with_encoder(encoder).ok()?;
    Some(out)
}

fn thumb_response(bytes: Vec<u8>, mime: &'static str) -> Response {
    let is_svg = mime.starts_with("image/svg");
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "private, max-age=86400")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if is_svg {
        builder = builder.header(
            header::CONTENT_SECURITY_POLICY,
            "sandbox; default-src 'none'; style-src 'unsafe-inline'",
        );
    }
    builder
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn api_thumb(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let (mounts, access_mode) = {
        let cfg = state.config.read().unwrap();
        (cfg.mounts.clone(), cfg.access_mode)
    };
    if access_mode == AccessMode::DropBox {
        return forbidden_access_mode_response(
            "Thumbnails are disabled in Drop-Box (upload-only) mode.",
        );
    }
    let resolved = match resolve_virtual_path(&mounts, &query.path) {
        Ok(resolved) => resolved,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };
    let raw_target = resolved.root.join(&resolved.rel);
    let sym_meta = match std::fs::symlink_metadata(&raw_target) {
        Ok(m) => m,
        Err(_) => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": "Item not found." })),
            )
                .into_response()
        }
    };
    if sym_meta.file_type().is_symlink() {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Refusing to access symbolic links." })),
        )
            .into_response();
    }

    let target_path = resolved.target;

    let ext = target_path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    let is_raster_image = sym_meta.is_file()
        && matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "ico"
        );

    let stamp = sym_meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let key = format!(
        "{}|{}|{}|{}",
        resolved.root.display(),
        resolved.rel.display(),
        stamp,
        sym_meta.len()
    );
    if let Some((bytes, mime)) = state
        .thumb_cache
        .lock()
        .ok()
        .and_then(|mut cache| cache.get(&key))
    {
        return thumb_response(bytes, mime);
    }

    if is_raster_image {
        let path = target_path.clone();
        let rendered = tokio::task::spawn_blocking(move || render_image_thumb(&path))
            .await
            .ok()
            .flatten();
        if let Some(bytes) = rendered {
            if let Ok(mut cache) = state.thumb_cache.lock() {
                cache.insert(key, bytes.clone(), "image/jpeg");
            }
            return thumb_response(bytes, "image/jpeg");
        }
        // Undecodable image (or an unsupported codec): fall back to the original.
        return serve_file_common(state, headers, query.path, false).await;
    }

    let svg = render_poster_thumb_svg(sym_meta.is_dir(), &ext);
    let bytes = svg.into_bytes();
    if let Ok(mut cache) = state.thumb_cache.lock() {
        cache.insert(key, bytes.clone(), "image/svg+xml; charset=utf-8");
    }
    thumb_response(bytes, "image/svg+xml; charset=utf-8")
}

pub(crate) enum ParsedByteRange {
    NoRange,
    Valid { start: u64, end: u64 },
    Unsatisfiable,
}

pub(crate) fn parse_byte_range(headers: &HeaderMap, total_len: u64) -> ParsedByteRange {
    let raw_header = match headers.get(header::RANGE) {
        Some(val) => match val.to_str() {
            Ok(s) => s.trim(),
            Err(_) => return ParsedByteRange::NoRange,
        },
        None => return ParsedByteRange::NoRange,
    };

    let spec = match raw_header.strip_prefix("bytes=") {
        Some(s) => s.trim(),
        None => return ParsedByteRange::NoRange,
    };

    // Only single byte ranges are served as 206; first range segment is parsed
    let first_range = spec.split(',').next().unwrap_or("").trim();
    let (start_str, end_str) = match first_range.split_once('-') {
        Some((s, e)) => (s.trim(), e.trim()),
        None => return ParsedByteRange::NoRange,
    };

    if total_len == 0 {
        return ParsedByteRange::Unsatisfiable;
    }

    if start_str.is_empty() {
        // Suffix byte range: bytes=-<suffix_len>
        let suffix_len: u64 = match end_str.parse() {
            Ok(n) if n > 0 => n,
            _ => return ParsedByteRange::Unsatisfiable,
        };
        let start = total_len.saturating_sub(suffix_len);
        let end = total_len - 1;
        ParsedByteRange::Valid { start, end }
    } else {
        let start: u64 = match start_str.parse() {
            Ok(n) => n,
            Err(_) => return ParsedByteRange::NoRange,
        };
        if start >= total_len {
            return ParsedByteRange::Unsatisfiable;
        }
        let end: u64 = if end_str.is_empty() {
            total_len - 1
        } else {
            match end_str.parse::<u64>() {
                Ok(n) => n.min(total_len - 1),
                Err(_) => return ParsedByteRange::NoRange,
            }
        };
        if start > end {
            return ParsedByteRange::Unsatisfiable;
        }
        ParsedByteRange::Valid { start, end }
    }
}

async fn serve_file_common(
    state: Arc<SharedServerState>,
    headers: HeaderMap,
    rel_path: String,
    as_attachment: bool,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let (mounts, access_mode) = {
        let cfg = state.config.read().unwrap();
        (cfg.mounts.clone(), cfg.access_mode)
    };
    if access_mode == AccessMode::DropBox {
        return forbidden_access_mode_response(
            "File previews and downloads are disabled in Drop-Box (upload-only) mode.",
        );
    }
    let target_file = match resolve_virtual_path(&mounts, &rel_path) {
        Ok(resolved) => resolved.target,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };

    if !target_file.exists() || !target_file.is_file() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "File not found." })),
        )
            .into_response();
    }

    build_file_response(state, headers, target_file, as_attachment).await
}

async fn build_file_response(
    state: Arc<SharedServerState>,
    headers: HeaderMap,
    target_file: PathBuf,
    as_attachment: bool,
) -> Response {
    let mut file = match tokio::fs::File::open(&target_file).await {
        Ok(f) => f,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": format!("Failed to open file: {}", e) })),
            )
                .into_response()
        }
    };

    let file_size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    let file_name = target_file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    let guessed_mime = mime_guess::from_path(&target_file).first_or_octet_stream();
    let content_type_str = if !as_attachment
        && (guessed_mime == "text/html"
            || guessed_mime == "application/xhtml+xml"
            || guessed_mime == "text/xml"
            || guessed_mime == "application/xml")
    {
        "text/plain; charset=utf-8"
    } else {
        guessed_mime.as_ref()
    };

    let disposition = if as_attachment {
        format!(
            "attachment; filename=\"{}\"; filename*=UTF-8''{}",
            file_name.replace(['"', '\r', '\n'], ""),
            urlencoding::encode(&file_name)
        )
    } else {
        format!(
            "inline; filename=\"{}\"; filename*=UTF-8''{}",
            file_name.replace(['"', '\r', '\n'], ""),
            urlencoding::encode(&file_name)
        )
    };

    match parse_byte_range(&headers, file_size) {
        ParsedByteRange::Unsatisfiable => {
            let mut builder = Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_RANGE, format!("bytes */{}", file_size))
                .header(header::CONTENT_LENGTH, "0")
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");

            if guessed_mime != "application/pdf" {
                builder = builder.header(
                    header::CONTENT_SECURITY_POLICY,
                    "sandbox; default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'",
                );
            }

            builder
                .body(Body::empty())
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        ParsedByteRange::Valid { start, end } => {
            if let Err(e) = file.seek(std::io::SeekFrom::Start(start)).await {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": format!("Failed to seek file: {}", e) })),
                )
                    .into_response();
            }

            let chunk_len = end - start + 1;
            state.push_log(
                if as_attachment { "DOWNLOAD" } else { "VIEW" },
                format!("{} (bytes {}-{}/{})", file_name, start, end, file_size),
            );

            let limited_file = file.take(chunk_len);
            let client_id = state.touch_client(
                &extract_client_ip(&headers),
                &extract_user_agent(&headers),
                extract_session_token(&headers).as_deref(),
                0,
            );
            let counted_file =
                ByteCountingReader::new(limited_file, state.clone(), Some(client_id));
            let stream = ReaderStream::new(counted_file);
            let body = Body::from_stream(stream);

            let mut builder = Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, content_type_str)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {}-{}/{}", start, end, file_size),
                )
                .header(header::CONTENT_LENGTH, chunk_len.to_string())
                .header(header::CONTENT_DISPOSITION, disposition)
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");

            if guessed_mime != "application/pdf" {
                builder = builder.header(
                    header::CONTENT_SECURITY_POLICY,
                    "sandbox; default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'",
                );
            }

            builder
                .body(body)
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        ParsedByteRange::NoRange => {
            state.push_log(
                if as_attachment { "DOWNLOAD" } else { "VIEW" },
                file_name,
            );

            let client_id = state.touch_client(
                &extract_client_ip(&headers),
                &extract_user_agent(&headers),
                extract_session_token(&headers).as_deref(),
                0,
            );
            let counted_file = ByteCountingReader::new(file, state.clone(), Some(client_id));
            let stream = ReaderStream::new(counted_file);
            let body = Body::from_stream(stream);

            let mut builder = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, content_type_str)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, file_size.to_string())
                .header(header::CONTENT_DISPOSITION, disposition)
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");

            if guessed_mime != "application/pdf" {
                builder = builder.header(
                    header::CONTENT_SECURITY_POLICY,
                    "sandbox; default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'",
                );
            }

            builder
                .body(body)
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
    }
}

struct TempZipFileReader {
    inner: tokio::fs::File,
    temp_path: PathBuf,
}

impl AsyncRead for TempZipFileReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl Drop for TempZipFileReader {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.temp_path);
    }
}

async fn build_zip_response(
    state: Arc<SharedServerState>,
    client_id: Option<String>,
    archive_base_name: String,
    log_detail_prefix: String,
    targets: Vec<(PathBuf, String)>,
) -> Response {
    let temp_path = std::env::temp_dir().join(format!("xshared-zip-{}.zip", Uuid::new_v4()));
    let temp_path_for_task = temp_path.clone();

    let build_res = tokio::task::spawn_blocking(move || -> Result<u64, String> {
        let file = std::fs::File::create(&temp_path_for_task)
            .map_err(|e| format!("Failed to create temporary ZIP file: {}", e))?;
        let writer = std::io::BufWriter::new(file);
        let mut zip = zip::ZipWriter::new(writer);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);

        for (target_path, prefix) in &targets {
            add_path_to_zip(&mut zip, target_path, prefix, options, 0)?;
        }

        let mut finished_writer = zip
            .finish()
            .map_err(|e| format!("Failed to finalize ZIP archive: {}", e))?;
        use std::io::Write;
        finished_writer
            .flush()
            .map_err(|e| format!("Failed to flush temporary ZIP archive: {}", e))?;
        let inner_file = finished_writer
            .into_inner()
            .map_err(|e| format!("Failed to sync temporary ZIP archive: {}", e))?;
        let len = inner_file
            .metadata()
            .map(|m| m.len())
            .map_err(|e| format!("Failed to inspect temporary ZIP size: {}", e))?;
        Ok(len)
    })
    .await;

    let zip_len = match build_res {
        Ok(Ok(len)) => len,
        Ok(Err(e)) => {
            let _ = tokio::fs::remove_file(&temp_path).await;
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": e })),
            )
                .into_response();
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&temp_path).await;
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": format!("ZIP task error: {}", e) })),
            )
                .into_response();
        }
    };

    let async_file = match tokio::fs::File::open(&temp_path).await {
        Ok(f) => f,
        Err(e) => {
            let _ = tokio::fs::remove_file(&temp_path).await;
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "error": format!("Failed to open temporary ZIP archive: {}", e)
                })),
            )
                .into_response();
        }
    };

    // Unlink immediately on platforms that allow removing an open file (Unix),
    // and also retain a Drop guard on TempZipFileReader for Windows cleanup.
    let _ = std::fs::remove_file(&temp_path);

    state.push_log(
        "DOWNLOAD-ZIP",
        format!("{} ({} bytes)", log_detail_prefix, zip_len),
    );

    let disposition = format!(
        "attachment; filename=\"{}.zip\"; filename*=UTF-8''{}.zip",
        archive_base_name.replace(['"', '\r', '\n'], ""),
        urlencoding::encode(&archive_base_name)
    );

    let temp_reader = TempZipFileReader {
        inner: async_file,
        temp_path,
    };
    let counted_reader = ByteCountingReader::new(temp_reader, state.clone(), client_id);
    let stream = ReaderStream::new(counted_reader);
    let body = Body::from_stream(stream);

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_LENGTH, zip_len.to_string())
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn api_zip(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let (mounts, access_mode) = {
        let cfg = state.config.read().unwrap();
        (cfg.mounts.clone(), cfg.access_mode)
    };
    if access_mode == AccessMode::DropBox {
        return forbidden_access_mode_response(
            "ZIP downloads are disabled in Drop-Box (upload-only) mode.",
        );
    }
    let target_dir = match resolve_virtual_path(&mounts, &query.path) {
        Ok(resolved) => resolved.target,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };

    if !target_dir.exists() || !target_dir.is_dir() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Folder not found." })),
        )
            .into_response();
    }

    let folder_name = target_dir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "xshared-archive".to_string());

    let log_prefix = format!("{}.zip", folder_name);
    let client_id = state.touch_client(
        &extract_client_ip(&headers),
        &extract_user_agent(&headers),
        extract_session_token(&headers).as_deref(),
        0,
    );
    build_zip_response(
        state,
        Some(client_id),
        folder_name,
        log_prefix,
        vec![(target_dir, String::new())],
    )
    .await
}

#[derive(Deserialize)]
struct ZipMultiRequest {
    paths: Vec<String>,
}

async fn api_zip_multi(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<ZipMultiRequest>,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    if payload.paths.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "No items selected for ZIP archive." })),
        )
            .into_response();
    }

    let (mounts, access_mode) = {
        let cfg = state.config.read().unwrap();
        (cfg.mounts.clone(), cfg.access_mode)
    };
    if access_mode == AccessMode::DropBox {
        return forbidden_access_mode_response(
            "ZIP downloads are disabled in Drop-Box (upload-only) mode.",
        );
    }
    let mut resolved_targets = Vec::new();
    for raw_rel in &payload.paths {
        if let Ok(resolved) = resolve_virtual_path(&mounts, raw_rel) {
            let target = resolved.target;
            if target.exists() {
                let prefix = if target.is_dir() {
                    target
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string()
                } else {
                    String::new()
                };
                resolved_targets.push((target, prefix));
            }
        }
    }

    if resolved_targets.is_empty() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Selected items not found." })),
        )
            .into_response();
    }

    let archive_count = resolved_targets.len();
    let log_prefix = format!("xshared-selected.zip ({} items)", archive_count);
    let client_id = state.touch_client(
        &extract_client_ip(&headers),
        &extract_user_agent(&headers),
        extract_session_token(&headers).as_deref(),
        0,
    );
    build_zip_response(
        state,
        Some(client_id),
        "xshared-selected".to_string(),
        log_prefix,
        resolved_targets,
    )
    .await
}

fn add_path_to_zip<W: std::io::Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    path: &Path,
    prefix: &str,
    options: zip::write::SimpleFileOptions,
    depth: usize,
) -> Result<(), String> {
    if depth > 6 {
        return Ok(());
    }
    let sym_meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => return Ok(()),
    };
    if sym_meta.file_type().is_symlink() {
        return Ok(());
    }
    if sym_meta.is_file() {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if name == ".DS_Store" || is_reserved_entry(&name) {
            return Ok(());
        }
        let zip_entry_name = if prefix.is_empty() {
            name
        } else {
            format!("{}/{}", prefix, name)
        };
        if let Ok(mut src_file) = std::fs::File::open(path) {
            zip.start_file(zip_entry_name, options)
                .map_err(|e| format!("Failed to add file to ZIP: {}", e))?;
            std::io::copy(&mut src_file, zip)
                .map_err(|e| format!("Failed to write ZIP content: {}", e))?;
        }
    } else if sym_meta.is_dir() {
        if let Ok(read_dir) = std::fs::read_dir(path) {
            for entry in read_dir.flatten() {
                if let Ok(ft) = entry.file_type() {
                    if ft.is_symlink() {
                        continue;
                    }
                    let child_path = entry.path();
                    if ft.is_dir() {
                        let dir_name = entry.file_name().to_string_lossy().to_string();
                        let next_prefix = if prefix.is_empty() {
                            dir_name
                        } else {
                            format!("{}/{}", prefix, dir_name)
                        };
                        add_path_to_zip(
                            zip,
                            &child_path,
                            &next_prefix,
                            options,
                            depth + 1,
                        )?;
                    } else if ft.is_file() {
                        add_path_to_zip(
                            zip,
                            &child_path,
                            prefix,
                            options,
                            depth + 1,
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}

async fn api_delete(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let (mounts, access_mode, allow_delete, trash_enabled) = {
        let cfg = state.config.read().unwrap();
        (
            cfg.mounts.clone(),
            cfg.access_mode,
            cfg.allow_delete,
            cfg.trash_enabled,
        )
    };

    if !allow_delete || access_mode != AccessMode::ReadWrite {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "File deletion is disabled by the server host."
            })),
        )
            .into_response();
    }

    if query.path.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Cannot delete the root directory." })),
        )
            .into_response();
    }

    let rel = match sanitize_subpath(&query.path) {
        Ok(r) => r,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };
    let resolved = match resolve_virtual_path(&mounts, &query.path) {
        Ok(resolved) => resolved,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };
    let raw_target = resolved.root.join(&resolved.rel);
    if let Ok(sym_meta) = std::fs::symlink_metadata(&raw_target) {
        if sym_meta.file_type().is_symlink() {
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": "Refusing to delete symbolic links." })),
            )
                .into_response();
        }
    }

    let canonical_root = resolved.root.clone();
    let target = resolved.target;

    if target == canonical_root || !target.exists() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "File or folder not found." })),
        )
            .into_response();
    }

    let name = target
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    if is_reserved_entry(&name) {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "This folder belongs to xshared. Use Empty Trash instead."
            })),
        )
            .into_response();
    }

    let res = if trash_enabled {
        move_to_trash(&canonical_root, &target, &rel).map(|_| ())
    } else if target.is_dir() {
        std::fs::remove_dir_all(&target)
    } else {
        std::fs::remove_file(&target)
    };

    if let Err(e) = res {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Failed to delete {}: {}", name, e) })),
        )
            .into_response();
    }

    let log_line = if trash_enabled {
        format!("Moved {} to trash", name)
    } else {
        format!("Deleted {}", name)
    };
    state.push_log("DELETE", log_line);
    let affected_dir = rel
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    state.broadcast_fs_change("delete", &affected_dir);
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "trashed": trash_enabled })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct TrashItemRequest {
    path: String,
    name: String,
}

#[derive(Deserialize)]
struct TrashPathRequest {
    #[serde(default)]
    path: String,
}

/// Access check shared by the trash endpoints. Listing only needs a session;
/// restore and empty also require a writable board.
fn trash_access_guard(
    state: &SharedServerState,
    headers: &HeaderMap,
    write: bool,
) -> Result<(Vec<VirtualMount>, bool), Response> {
    if write {
        if let Err(resp) = same_origin(headers) {
            return Err(resp);
        }
    }
    if !is_authenticated(state, headers) {
        return Err(unauthorized_response());
    }
    let (mounts, access_mode, trash_enabled) = {
        let cfg = state.config.read().unwrap();
        (cfg.mounts.clone(), cfg.access_mode, cfg.trash_enabled)
    };
    if write && access_mode != AccessMode::ReadWrite {
        return Err(forbidden_access_mode_response(
            "Trash cannot be changed in this access mode.",
        ));
    }
    if access_mode == AccessMode::DropBox {
        return Err(forbidden_access_mode_response(
            "Trash is disabled in Drop-Box (upload-only) mode.",
        ));
    }
    Ok((mounts, trash_enabled))
}

fn mount_root_for(mounts: &[VirtualMount], raw_path: &str) -> Result<PathBuf, Response> {
    resolve_virtual_path(mounts, raw_path)
        .map(|resolved| resolved.root)
        .map_err(|msg| {
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        })
}

async fn api_trash_list(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    let (mounts, trash_enabled) = match trash_access_guard(&state, &headers, false) {
        Ok(ok) => ok,
        Err(resp) => return resp,
    };
    let root = match mount_root_for(&mounts, &query.path) {
        Ok(root) => root,
        Err(resp) => return resp,
    };
    let items = if trash_enabled {
        trash_entries(&root)
    } else {
        Vec::new()
    };
    (
        StatusCode::OK,
        Json(serde_json::json!({ "enabled": trash_enabled, "items": items })),
    )
        .into_response()
}

/// Moves one trash entry back to its original folder. Returns the restored
/// file name and the folder it landed in. Shared by the HTTP handler and the
/// desktop trash panel so both apply the same checks.
pub fn restore_trash_entry(
    server_root: &Path,
    name: &str,
) -> Result<(String, String), (StatusCode, String)> {
    let bad = || (StatusCode::BAD_REQUEST, "Invalid trash item.".to_string());
    if name.is_empty() || name.contains('/') || name.contains('\\') || is_reserved_entry(name) {
        return Err(bad());
    }
    let stored = trash_root(server_root).join(name);
    if let Ok(meta) = std::fs::symlink_metadata(&stored) {
        if meta.file_type().is_symlink() {
            return Err((
                StatusCode::FORBIDDEN,
                "Refusing to restore symbolic links.".to_string(),
            ));
        }
    }
    if !stored.exists() {
        return Err((
            StatusCode::NOT_FOUND,
            "Trash item no longer exists.".to_string(),
        ));
    }
    let rel = match sanitize_subpath(&trash_stored_rel(name)) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel,
        _ => return Err(bad()),
    };
    let parent = server_root.join(rel.parent().unwrap_or_else(|| Path::new("")));
    std::fs::create_dir_all(&parent).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to recreate the original folder: {}", e),
        )
    })?;
    let canonical_root = server_root.canonicalize().map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Shared root is unavailable: {}", e),
        )
    })?;
    let canonical_parent = parent.canonicalize().map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Restore folder is unavailable: {}", e),
        )
    })?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err((
            StatusCode::FORBIDDEN,
            "Access outside the shared folder is denied.".to_string(),
        ));
    }
    let original = rel
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "restored".to_string());
    let dest = unique_destination_path(&canonical_parent, &original);
    std::fs::rename(&stored, &dest).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to restore {}: {}", original, e),
        )
    })?;
    let restored = dest
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or(original);
    Ok((restored, rel.to_string_lossy().replace('\\', "/")))
}

/// Deletes every item in the mount trash. Returns how many entries went away.
pub fn empty_trash_root(server_root: &Path) -> std::io::Result<usize> {
    let trash = trash_root(server_root);
    if !trash.exists() {
        return Ok(0);
    }
    let count = trash_entries(server_root).len();
    std::fs::remove_dir_all(&trash)?;
    Ok(count)
}

async fn api_trash_restore(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<TrashItemRequest>,
) -> Response {
    let (mounts, trash_enabled) = match trash_access_guard(&state, &headers, true) {
        Ok(ok) => ok,
        Err(resp) => return resp,
    };
    if !trash_enabled {
        return forbidden_access_mode_response("Trash is disabled by the server host.");
    }
    let root = match mount_root_for(&mounts, &payload.path) {
        Ok(root) => root,
        Err(resp) => return resp,
    };
    match restore_trash_entry(&root, payload.name.trim()) {
        Ok((restored, rel)) => {
            state.push_log("TRASH", format!("Restored {}", restored));
            let rel_dir = rel.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
            state.broadcast_fs_change("restore", rel_dir);
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "name": restored })),
            )
                .into_response()
        }
        Err((status, message)) => {
            (status, Json(serde_json::json!({ "error": message }))).into_response()
        }
    }
}

async fn api_trash_empty(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<TrashPathRequest>,
) -> Response {
    let (mounts, trash_enabled) = match trash_access_guard(&state, &headers, true) {
        Ok(ok) => ok,
        Err(resp) => return resp,
    };
    if !trash_enabled {
        return forbidden_access_mode_response("Trash is disabled by the server host.");
    }
    let root = match mount_root_for(&mounts, &payload.path) {
        Ok(root) => root,
        Err(resp) => return resp,
    };
    if let Err(e) = empty_trash_root(&root) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Failed to empty trash: {}", e) })),
        )
            .into_response();
    }
    state.push_log("TRASH", "Emptied trash".to_string());
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response()
}

// ============================================================================
// EXPIRING & SINGLE-DOWNLOAD CAPABILITY SHARE LINKS (Milestone 3)
// ============================================================================

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn human_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, units[unit])
    } else {
        format!("{:.1} {}", value, units[unit])
    }
}

fn share_page_shell(title: &str, inner: &str) -> String {
    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>{title} | xshared</title>
<style>
@font-face {{
  font-family: "Uncut Sans";
  src: url("/assets/fonts/UncutSans-Variable.woff2") format("woff2");
  font-weight: 100 900;
  font-display: swap;
}}
:root {{
  --bg: #141210;
  --card: #1E1B18;
  --card-alt: #28231F;
  --ink: #F5EFE6;
  --ink-soft: #B9ADA0;
  --accent: #E06D3B;
  --accent-ink: #141210;
  --border: rgba(245, 239, 230, 0.10);
}}
@media (prefers-color-scheme: light) {{
  :root {{
    --bg: #F5F0E6;
    --card: #EBE4D6;
    --card-alt: #DFD6C4;
    --ink: #1E1B18;
    --ink-soft: #5E5348;
    --accent: #C85A28;
    --accent-ink: #FFFDF9;
    --border: rgba(30, 27, 24, 0.12);
  }}
}}
* {{ box-sizing: border-box; margin: 0; padding: 0; }}
body {{
  min-height: 100dvh;
  background: var(--bg);
  color: var(--ink);
  font-family: "Uncut Sans", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
  font-variant-numeric: tabular-nums;
  padding: 28px 18px 48px;
  display: flex;
  justify-content: center;
}}
.shell {{ width: min(720px, 100%); display: flex; flex-direction: column; gap: 14px; }}
.top {{ display: flex; align-items: center; justify-content: space-between; gap: 10px; }}
.brand {{ display: flex; align-items: center; gap: 8px; font-weight: 700; letter-spacing: -0.01em; }}
.brand svg {{ color: var(--accent); }}
.pill {{
  font-size: 0.78rem;
  color: var(--ink-soft);
  background: var(--card-alt);
  border-radius: 999px;
  padding: 5px 11px;
}}
.card {{
  background: var(--card);
  border-radius: 18px;
  padding: 22px;
  display: flex;
  flex-direction: column;
  gap: 14px;
}}
h1 {{ font-size: 1.35rem; font-weight: 650; line-height: 1.25; overflow-wrap: anywhere; }}
.meta {{ font-size: 0.86rem; color: var(--ink-soft); display: flex; flex-wrap: wrap; gap: 6px 14px; }}
.actions {{ display: flex; flex-wrap: wrap; gap: 8px; }}
.btn {{
  display: inline-flex;
  align-items: center;
  gap: 7px;
  text-decoration: none;
  font: inherit;
  font-size: 0.9rem;
  font-weight: 600;
  color: var(--ink);
  background: var(--card-alt);
  border-radius: 10px;
  padding: 10px 15px;
}}
.btn-accent {{ background: var(--accent); color: var(--accent-ink); }}
.rows {{ list-style: none; display: flex; flex-direction: column; gap: 3px; }}
.row {{
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 11px 12px;
  border-radius: 10px;
  color: var(--ink);
  text-decoration: none;
  background: transparent;
}}
.row:hover {{ background: var(--card-alt); }}
.row .name {{ flex: 1; overflow-wrap: anywhere; }}
.row .sub {{ font-size: 0.8rem; color: var(--ink-soft); }}
.row svg {{ color: var(--accent); flex: none; }}
.empty {{ color: var(--ink-soft); font-size: 0.9rem; padding: 8px 2px; }}
.crumbs {{ font-size: 0.84rem; color: var(--ink-soft); display: flex; flex-wrap: wrap; gap: 4px; }}
.crumbs a {{ color: var(--ink-soft); }}
footer {{ font-size: 0.76rem; color: var(--ink-soft); text-align: center; }}
.badge {{
  width: 54px; height: 54px; border-radius: 15px;
  background: var(--card-alt); color: var(--accent);
  display: inline-flex; align-items: center; justify-content: center;
}}
.center {{ align-items: center; text-align: center; }}
.dual {{ font-size: 0.84rem; color: var(--ink-soft); border-top: 1px solid var(--border); padding-top: 12px; width: 100%; line-height: 1.5; }}
</style>
</head>
<body>
<main class="shell">
{inner}
<footer>Shared via xshared over an encrypted local connection.</footer>
</main>
</body>
</html>"##,
        title = escape_html(title),
        inner = inner
    )
}

fn share_status_response(
    status: StatusCode,
    title_en: &str,
    body_en: &str,
    title_id: &str,
    body_id: &str,
) -> Response {
    let inner = format!(
        r##"<section class="card center" role="alert">
  <div class="badge" aria-hidden="true">
    <svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
      <path d="M12 9v4" /><path d="M12 17h.01" /><path d="M5 19h14a2 2 0 0 0 1.84 -2.75l-7.16 -12.5a2 2 0 0 0 -3.46 0l-7.16 12.5a2 2 0 0 0 1.84 2.75" />
    </svg>
  </div>
  <h1>{title_en}</h1>
  <p class="meta">{body_en}</p>
  <div class="dual"><strong>{title_id}</strong><br>{body_id}</div>
</section>"##,
        title_en = escape_html(title_en),
        body_en = escape_html(body_en),
        title_id = escape_html(title_id),
        body_id = escape_html(body_id)
    );
    (
        status,
        [
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
            (header::REFERRER_POLICY, "no-referrer"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; style-src 'unsafe-inline'; font-src 'self'; img-src 'self' data:",
            ),
        ],
        Html(share_page_shell(title_en, &inner)),
    )
        .into_response()
}

fn share_not_found_page() -> Response {
    share_status_response(
        StatusCode::NOT_FOUND,
        "Share link not found",
        "This link is unknown, was revoked by the host, or never existed.",
        "Tautan tidak ditemukan",
        "Tautan ini tidak dikenal, sudah dicabut oleh host, atau tidak pernah ada.",
    )
}

fn share_gone_page(reason: &str) -> Response {
    match reason {
        "expired" => share_status_response(
            StatusCode::GONE,
            "Share link expired",
            "This share link has reached its expiry time. Ask the host for a fresh link.",
            "Tautan sudah kedaluwarsa",
            "Tautan ini sudah mencapai waktu kedaluwarsa. Minta host membuat tautan baru.",
        ),
        _ => share_status_response(
            StatusCode::GONE,
            "Download limit reached",
            "This share link has no downloads left. Ask the host for a new link.",
            "Kuota unduhan habis",
            "Kuota unduhan tautan ini sudah habis. Minta host membuat tautan baru.",
        ),
    }
}

fn share_login_required_page() -> Response {
    share_status_response(
        StatusCode::UNAUTHORIZED,
        "Password required",
        "This share link still requires the board password. Open the board, sign in, then retry this link.",
        "Kata sandi diperlukan",
        "Tautan ini masih memerlukan kata sandi papan. Buka papan, masuk, lalu buka tautan ini lagi.",
    )
}

/// Join a sub path under a share root, rejecting traversal and symlink escapes.
fn resolve_within_share(base: &Path, raw_sub: &str) -> Result<PathBuf, String> {
    let canonical_base = std::fs::canonicalize(base)
        .map_err(|_| "Shared item is no longer available.".to_string())?;
    let rel = sanitize_subpath(raw_sub).map_err(|e| e.to_string())?;
    let candidate = canonical_base.join(&rel);
    let meta = std::fs::symlink_metadata(&candidate)
        .map_err(|_| "Item not found inside this share.".to_string())?;
    if meta.file_type().is_symlink() {
        return Err("Symbolic links cannot be accessed through a share link.".to_string());
    }
    let canonical = std::fs::canonicalize(&candidate)
        .map_err(|_| "Item not found inside this share.".to_string())?;
    if !canonical.starts_with(&canonical_base) {
        return Err("Access outside this share is denied.".to_string());
    }
    Ok(canonical)
}

fn share_remaining_label(link: &ShareLink) -> String {
    match link.remaining_secs_at(Instant::now()) {
        Some(secs) => {
            if secs >= 3600 {
                format!("expires in {}h", secs / 3600)
            } else if secs >= 60 {
                format!("expires in {}m", secs / 60)
            } else {
                format!("expires in {}s", secs)
            }
        }
        None => "stays active until the server stops".to_string(),
    }
}

fn render_share_folder_page(
    link: &ShareLink,
    share_root: &Path,
    current_dir: &Path,
    sub_path: &str,
) -> String {
    let mut rows: Vec<(String, bool, u64, String, String)> = Vec::new();
    if let Ok(read_dir) = std::fs::read_dir(current_dir) {
        for item in read_dir.flatten() {
            let name = item.file_name().to_string_lossy().to_string();
            if name == ".DS_Store" || is_reserved_entry(&name) {
                continue;
            }
            let meta = match std::fs::symlink_metadata(item.path()) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let is_dir = meta.is_dir();
            let modified = meta
                .modified()
                .ok()
                .map(|t| {
                    let dt: chrono::DateTime<Local> = t.into();
                    dt.format("%d %b %Y %H:%M").to_string()
                })
                .unwrap_or_else(|| "unknown".to_string());
            let rel = item
                .path()
                .strip_prefix(share_root)
                .unwrap_or(&item.path())
                .to_string_lossy()
                .replace('\\', "/");
            rows.push((name, is_dir, if is_dir { 0 } else { meta.len() }, modified, rel));
        }
    }
    rows.sort_by(|a, b| match (a.1, b.1) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.0.to_lowercase().cmp(&b.0.to_lowercase()),
    });

    let folder_count = rows.iter().filter(|r| r.1).count();
    let file_count = rows.len().saturating_sub(folder_count);

    let mut list_html = String::new();
    if rows.is_empty() {
        list_html.push_str(
            r##"<p class="empty">This shared folder is empty. / Folder yang dibagikan ini kosong.</p>"##,
        );
    } else {
        list_html.push_str(r#"<ul class="rows">"#);
        for (name, is_dir, size, modified, rel) in &rows {
            let icon = if *is_dir {
                r##"<path d="M5 4h4l3 3h7a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-11a2 2 0 0 1 2 -2" />"##
            } else {
                r##"<path d="M14 3v4a1 1 0 0 0 1 1h4" /><path d="M17 21h-10a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2h7l5 5v11a2 2 0 0 1 -2 2" />"##
            };
            let href = if *is_dir {
                format!("/s/{}?path={}", link.token, urlencoding::encode(rel))
            } else {
                format!(
                    "/s/{}/download?path={}",
                    link.token,
                    urlencoding::encode(rel)
                )
            };
            let sub = if *is_dir {
                "Folder".to_string()
            } else {
                format!("{} · {}", human_bytes(*size), modified)
            };
            list_html.push_str(&format!(
                r##"<li><a class="row" href="{href}"><svg class="icon" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{icon}</svg><span class="name">{name}</span><span class="sub">{sub}</span></a></li>"##,
                href = escape_html(&href),
                icon = icon,
                name = escape_html(name),
                sub = escape_html(&sub)
            ));
        }
        list_html.push_str("</ul>");
    }

    let mut crumbs = format!(
        r##"<a href="/s/{token}">{root}</a>"##,
        token = link.token,
        root = escape_html(&link.name)
    );
    if !sub_path.trim().is_empty() {
        let mut acc = String::new();
        for part in sub_path.split('/').filter(|p| !p.is_empty()) {
            acc = if acc.is_empty() {
                part.to_string()
            } else {
                format!("{}/{}", acc, part)
            };
            crumbs.push_str(" / ");
            crumbs.push_str(&format!(
                r##"<a href="/s/{token}?path={path}">{label}</a>"##,
                token = link.token,
                path = urlencoding::encode(&acc),
                label = escape_html(part)
            ));
        }
    }

    let mut actions = format!(
        r##"<a class="btn btn-accent" href="/s/{}/zip"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 20.735a2 2 0 0 1 -1 -1.735v-14a2 2 0 0 1 2 -2h7l5 5v11a2 2 0 0 1 -2 2h-1" /><path d="M11 17a2 2 0 0 1 2 2v2a1 1 0 0 1 -1 1h-2a1 1 0 0 1 -1 -1v-2a2 2 0 0 1 2 -2" /></svg>Download ZIP / Unduh ZIP</a>"##,
        link.token
    );
    if !sub_path.trim().is_empty() {
        actions.push_str(&format!(
            r##"<a class="btn" href="/s/{}">Back / Kembali</a>"##,
            link.token
        ));
    }

    let folders_label = if folder_count == 1 {
        "1 folder".to_string()
    } else {
        format!("{} folders", folder_count)
    };
    let files_label = if file_count == 1 {
        "1 file".to_string()
    } else {
        format!("{} files", file_count)
    };
    let quota_label = match link.remaining_downloads() {
        Some(0) => "no downloads left".to_string(),
        Some(1) => "1 download left".to_string(),
        Some(n) => format!("{} downloads left", n),
        None => "unlimited downloads".to_string(),
    };
    let id_remaining = match link.remaining_secs_at(Instant::now()) {
        Some(secs) if secs >= 3600 => format!("kedaluwarsa dalam {} jam", secs / 3600),
        Some(secs) if secs >= 60 => format!("kedaluwarsa dalam {} menit", secs / 60),
        Some(secs) => format!("kedaluwarsa dalam {} detik", secs),
        None => "aktif sampai server berhenti".to_string(),
    };
    let id_quota = match link.remaining_downloads() {
        Some(0) => "kuota unduhan habis".to_string(),
        Some(n) => format!("sisa {} unduhan", n),
        None => "unduhan tanpa batas".to_string(),
    };

    let inner = format!(
        r##"<header class="top">
  <div class="brand">
    <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 7a2 2 0 0 1 2 -2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2z" /></svg>
    xshared
  </div>
  <span class="pill">Shared folder / Folder dibagikan</span>
</header>
<section class="card">
  <h1>{name}</h1>
  <p class="meta"><span>{folders}, {files}</span><span>{remaining}</span><span>{quota}</span></p>
  <div class="dual" style="border-top: 0; padding-top: 0;">{folders_id} folder, {files_id} berkas · {id_remaining} · {id_quota}</div>
  <nav class="crumbs" aria-label="Shared folder path">{crumbs}</nav>
  <div class="actions">{actions}</div>
  {list}
</section>"##,
        name = escape_html(&link.name),
        folders = folders_label,
        files = files_label,
        remaining = escape_html(&share_remaining_label(link)),
        quota = escape_html(&quota_label),
        folders_id = folder_count,
        files_id = file_count,
        id_remaining = escape_html(&id_remaining),
        id_quota = escape_html(&id_quota),
        crumbs = crumbs,
        actions = actions,
        list = list_html
    );
    share_page_shell(&link.name, &inner)
}

/// Serve the bytes of a share target without the global board session gate.
async fn serve_share_target(
    state: Arc<SharedServerState>,
    headers: HeaderMap,
    token: &str,
    raw_sub: &str,
    expect_file: bool,
    as_attachment: bool,
) -> Response {
    let link = match state.begin_share_transfer(token) {
        ShareAccess::Active(link) => link,
        ShareAccess::Expired => return share_gone_page("expired"),
        ShareAccess::Exhausted => return share_gone_page("exhausted"),
        ShareAccess::NotFound => return share_not_found_page(),
    };
    if !link.bypass_password && !is_authenticated(&state, &headers) {
        return share_login_required_page();
    }
    let mounts = match state.config.read() {
        Ok(cfg) => cfg.mounts.clone(),
        Err(_) => return share_not_found_page(),
    };
    let share_root = match resolve_virtual_path(&mounts, &link.rel_path) {
        Ok(resolved) => resolved.target,
        Err(_) => return share_not_found_page(),
    };
    let target = if raw_sub.trim().is_empty() {
        share_root
    } else {
        match resolve_within_share(&share_root, raw_sub) {
            Ok(path) => path,
            Err(msg) => {
                return share_status_response(
                    StatusCode::FORBIDDEN,
                    "Access denied",
                    &msg,
                    "Akses ditolak",
                    "Item ini berada di luar cakupan tautan berbagi.",
                )
            }
        }
    };
    if expect_file {
        if !target.is_file() {
            return share_status_response(
                StatusCode::NOT_FOUND,
                "File not found",
                "The shared file no longer exists on the host.",
                "Berkas tidak ditemukan",
                "Berkas yang dibagikan sudah tidak ada di host.",
            );
        }
        return build_file_response(state, headers, target, as_attachment).await;
    }
    if !target.is_dir() {
        return share_status_response(
            StatusCode::NOT_FOUND,
            "Folder not found",
            "The shared folder no longer exists on the host.",
            "Folder tidak ditemukan",
            "Folder yang dibagikan sudah tidak ada di host.",
        );
    }
    let client_id = state.touch_client(
        &extract_client_ip(&headers),
        &extract_user_agent(&headers),
        extract_session_token(&headers).as_deref(),
        0,
    );
    let folder_name = target
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| link.name.clone());
    build_zip_response(
        state,
        Some(client_id),
        folder_name.clone(),
        format!("{}.zip (share link)", folder_name),
        vec![(target, String::new())],
    )
    .await
}

#[derive(Deserialize)]
struct SharePageQuery {
    #[serde(default)]
    path: String,
}

async fn share_page(
    State(state): State<Arc<SharedServerState>>,
    AxumPath(token): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<SharePageQuery>,
) -> Response {
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return blocked_client_html_response();
    }

    let link = match state.check_share_access(&token) {
        ShareAccess::Active(link) => link,
        ShareAccess::Expired => return share_gone_page("expired"),
        ShareAccess::Exhausted => return share_gone_page("exhausted"),
        ShareAccess::NotFound => return share_not_found_page(),
    };

    if !link.bypass_password && !is_authenticated(&state, &headers) {
        return share_login_required_page();
    }

    let (mounts, access_mode) = match state.config.read() {
        Ok(cfg) => (cfg.mounts.clone(), cfg.access_mode),
        Err(_) => return share_not_found_page(),
    };
    if access_mode == AccessMode::DropBox {
        return share_status_response(
            StatusCode::FORBIDDEN,
            "Sharing disabled",
            "This board is in Drop-Box mode, so shared downloads are disabled.",
            "Berbagi dinonaktifkan",
            "Papan ini berada dalam mode Kotak Masuk, sehingga unduhan berbagi dinonaktifkan.",
        );
    }

    let target = match resolve_virtual_path(&mounts, &link.rel_path) {
        Ok(resolved) => resolved.target,
        Err(_) => return share_gone_page("expired"),
    };
    if !target.exists() {
        return share_status_response(
            StatusCode::NOT_FOUND,
            "Item no longer available",
            "The shared item was moved or deleted on the host.",
            "Item tidak tersedia lagi",
            "Item yang dibagikan sudah dipindahkan atau dihapus di host.",
        );
    }
    if let Ok(meta) = std::fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() {
            return share_status_response(
                StatusCode::FORBIDDEN,
                "Access denied",
                "Symbolic links cannot be served through share links.",
                "Akses ditolak",
                "Tautan simbolik tidak dapat disajikan melalui tautan berbagi.",
            );
        }
    }

    match link.kind {
        ShareKind::File => {
            if !target.is_file() {
                return share_status_response(
                    StatusCode::NOT_FOUND,
                    "File not found",
                    "The shared file no longer exists on the host.",
                    "Berkas tidak ditemukan",
                    "Berkas yang dibagikan sudah tidak ada di host.",
                );
            }
            match state.begin_share_transfer(&token) {
                ShareAccess::Active(_) => {}
                ShareAccess::Expired => return share_gone_page("expired"),
                ShareAccess::Exhausted => return share_gone_page("exhausted"),
                ShareAccess::NotFound => return share_not_found_page(),
            }
            build_file_response(state, headers, target, false).await
        }
        ShareKind::Folder => {
            if !target.is_dir() {
                return share_status_response(
                    StatusCode::NOT_FOUND,
                    "Folder not found",
                    "The shared folder no longer exists on the host.",
                    "Folder tidak ditemukan",
                    "Folder yang dibagikan sudah tidak ada di host.",
                );
            }
            let current_dir = if query.path.trim().is_empty() {
                target.clone()
            } else {
                match resolve_within_share(&target, &query.path) {
                    Ok(path) => path,
                    Err(_) => return share_not_found_page(),
                }
            };
            if !current_dir.is_dir() {
                return share_not_found_page();
            }
            let html = render_share_folder_page(&link, &target, &current_dir, &query.path);
            (
                [
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
                    (header::REFERRER_POLICY, "no-referrer"),
                    (
                        header::CONTENT_SECURITY_POLICY,
                        "default-src 'none'; style-src 'unsafe-inline'; font-src 'self'; img-src 'self' data:",
                    ),
                ],
                Html(html),
            )
                .into_response()
        }
    }
}

async fn share_download(
    State(state): State<Arc<SharedServerState>>,
    AxumPath(token): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<SharePageQuery>,
) -> Response {
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return blocked_client_html_response();
    }
    let link = match state.check_share_access(&token) {
        ShareAccess::Active(link) => link,
        ShareAccess::Expired => return share_gone_page("expired"),
        ShareAccess::Exhausted => return share_gone_page("exhausted"),
        ShareAccess::NotFound => return share_not_found_page(),
    };
    if link.kind == ShareKind::Folder && query.path.trim().is_empty() {
        return (
            StatusCode::TEMPORARY_REDIRECT,
            [(header::LOCATION, format!("/s/{}/zip", token))],
        )
            .into_response();
    }
    if !link.bypass_password && !is_authenticated(&state, &headers) {
        return share_login_required_page();
    }
    serve_share_target(state, headers, &token, &query.path, true, true).await
}

async fn share_zip(
    State(state): State<Arc<SharedServerState>>,
    AxumPath(token): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<SharePageQuery>,
) -> Response {
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return blocked_client_html_response();
    }
    let link = match state.check_share_access(&token) {
        ShareAccess::Active(link) => link,
        ShareAccess::Expired => return share_gone_page("expired"),
        ShareAccess::Exhausted => return share_gone_page("exhausted"),
        ShareAccess::NotFound => return share_not_found_page(),
    };
    if link.kind != ShareKind::Folder {
        return share_not_found_page();
    }
    if !link.bypass_password && !is_authenticated(&state, &headers) {
        return share_login_required_page();
    }
    serve_share_target(state, headers, &token, &query.path, false, true).await
}

#[derive(Deserialize)]
struct ShareCreateRequest {
    #[serde(default)]
    path: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    expiry: String,
    #[serde(default)]
    max_downloads: u64,
    #[serde(default)]
    bypass_password: bool,
}

async fn api_share_create(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<ShareCreateRequest>,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return blocked_client_json_response();
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let (mounts, access_mode, password_enabled) = {
        let cfg = match state.config.read() {
            Ok(c) => c,
            Err(_) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": "Server configuration is unavailable." })),
                )
                    .into_response()
            }
        };
        (
            cfg.mounts.clone(),
            cfg.access_mode,
            cfg.password.as_ref().map(|p| !p.is_empty()).unwrap_or(false),
        )
    };

    if access_mode == AccessMode::DropBox {
        return forbidden_access_mode_response(
            "Share links are disabled in Drop-Box (upload-only) mode.",
        );
    }

    let rel = match sanitize_subpath(&payload.path) {
        Ok(r) => r,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };
    if rel.as_os_str().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "Choose a file or subfolder to share. The shared root itself cannot be linked."
            })),
        )
            .into_response();
    }

    let resolved = match resolve_virtual_path(&mounts, &payload.path) {
        Ok(resolved) => resolved,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };
    let raw_target = resolved.root.join(&resolved.rel);
    let sym_meta = match std::fs::symlink_metadata(&raw_target) {
        Ok(m) => m,
        Err(_) => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": "Item not found." })),
            )
                .into_response()
        }
    };
    if sym_meta.file_type().is_symlink() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Symbolic links cannot be shared." })),
        )
            .into_response();
    }
    let target = resolved.target;
    if !target.exists() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Item not found." })),
        )
            .into_response();
    }

    let actual_kind = if target.is_dir() {
        ShareKind::Folder
    } else {
        ShareKind::File
    };
    if !payload.kind.trim().is_empty() {
        match ShareKind::from_code(&payload.kind) {
            Some(requested) if requested == actual_kind => {}
            Some(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": "kind does not match the selected item." })),
                )
                    .into_response()
            }
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": "kind must be \"file\" or \"folder\"." })),
                )
                    .into_response()
            }
        }
    }

    let expiry = if payload.expiry.trim().is_empty() {
        ShareExpiry::Hour1
    } else {
        match ShareExpiry::from_code(&payload.expiry) {
            Some(value) => value,
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "error": "expiry must be one of 15m, 1h, 24h, until_stop."
                    })),
                )
                    .into_response()
            }
        }
    };

    if payload.max_downloads > 10_000 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "max_downloads must be 0 (unlimited) or 10000 at most." })),
        )
            .into_response();
    }
    let max_downloads = if payload.max_downloads == 0 {
        None
    } else {
        Some(payload.max_downloads)
    };
    let bypass_password = payload.bypass_password && password_enabled;

    let rel_path = rel.to_string_lossy().replace('\\', "/");
    let name = target
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| rel_path.clone());

    let link = match state.create_share_link(
        &rel_path,
        &name,
        actual_kind,
        expiry,
        max_downloads,
        bypass_password,
    ) {
        Ok(link) => link,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };

    state.push_log(
        "SHARE",
        format!(
            "Created {} share link for {} ({})",
            link.kind.as_code(),
            rel_path,
            link.expiry_code
        ),
    );

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "link": state.share_link_dto(&link),
            "password_enabled": password_enabled
        })),
    )
        .into_response()
}

async fn api_share_list(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    let access_mode = state
        .config
        .read()
        .map(|c| c.access_mode)
        .unwrap_or_default();
    if access_mode == AccessMode::DropBox {
        return forbidden_access_mode_response(
            "Share links are disabled in Drop-Box (upload-only) mode.",
        );
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({ "links": state.list_share_links() })),
    )
        .into_response()
}

async fn api_share_revoke(
    State(state): State<Arc<SharedServerState>>,
    AxumPath(token): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = same_origin(&headers) {
        return resp;
    }
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }
    let access_mode = state
        .config
        .read()
        .map(|c| c.access_mode)
        .unwrap_or_default();
    if access_mode == AccessMode::DropBox {
        return forbidden_access_mode_response(
            "Share links are disabled in Drop-Box (upload-only) mode.",
        );
    }
    let trimmed = token.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "A valid share token is required." })),
        )
            .into_response();
    }
    if state.revoke_share_link(trimmed) {
        state.push_log("SHARE", "Revoked share link");
        (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "token": trimmed })),
        )
            .into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Share link not found or already expired." })),
        )
            .into_response()
    }
}

#[cfg(test)]
mod share_tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xshared-share-{}-{}", tag, Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp share root");
        dir
    }

    fn test_state(root: PathBuf) -> Arc<SharedServerState> {
        SharedServerState::new(ServerConfig {
            mounts: VirtualMount::from_paths(&[root]),
            port: 0,
            bind_ip: Some("127.0.0.1".to_string()),
            password: None,
            access_mode: AccessMode::ReadWrite,
            allow_delete: false,
            trash_enabled: false,
            upload_conflict: UploadConflict::Rename,
            speed_limit_kbps: 0,
            dlna_enabled: false,
            dlna_port: 8200,
        })
    }

    fn sample_link(expires_at: Option<Instant>, max_downloads: Option<u64>) -> ShareLink {
        ShareLink {
            token: "t".to_string(),
            rel_path: "file.txt".to_string(),
            name: "file.txt".to_string(),
            kind: ShareKind::File,
            expiry_code: "1h".to_string(),
            expires_at,
            max_downloads,
            download_count: 0,
            view_count: 0,
            bypass_password: false,
            created_at: Instant::now(),
            created_at_label: "now".to_string(),
        }
    }

    #[test]
    fn expiry_codes_parse_and_map_to_ttls() {
        assert_eq!(ShareExpiry::from_code("15m"), Some(ShareExpiry::Minutes15));
        assert_eq!(ShareExpiry::from_code("1H"), Some(ShareExpiry::Hour1));
        assert_eq!(ShareExpiry::from_code("24h"), Some(ShareExpiry::Hours24));
        assert_eq!(
            ShareExpiry::from_code("until_stop"),
            Some(ShareExpiry::UntilStop)
        );
        assert_eq!(ShareExpiry::from_code("until-stop"), Some(ShareExpiry::UntilStop));
        assert_eq!(ShareExpiry::from_code("banana"), None);
        assert_eq!(
            ShareExpiry::Minutes15.ttl(),
            Some(std::time::Duration::from_secs(900))
        );
        assert_eq!(ShareExpiry::Hour1.ttl(), Some(std::time::Duration::from_secs(3600)));
        assert_eq!(
            ShareExpiry::Hours24.ttl(),
            Some(std::time::Duration::from_secs(86_400))
        );
        assert_eq!(ShareExpiry::UntilStop.ttl(), None);
        assert_eq!(ShareExpiry::UntilStop.as_code(), "until_stop");
    }

    #[test]
    fn share_link_expiry_boundaries_are_exclusive() {
        let now = Instant::now();
        let mut link = sample_link(Some(now + std::time::Duration::from_secs(60)), None);
        assert!(link.is_active_at(now));
        assert_eq!(link.remaining_secs_at(now), Some(60));
        assert!(!link.is_expired_at(now));
        assert!(link.is_expired_at(now + std::time::Duration::from_secs(60)));
        assert!(!link.is_active_at(now + std::time::Duration::from_secs(61)));
        assert_eq!(link.remaining_secs_at(now + std::time::Duration::from_secs(90)), Some(0));

        link.expires_at = None;
        assert!(link.is_active_at(now + std::time::Duration::from_secs(1_000_000)));
        assert_eq!(link.remaining_secs_at(now), None);
    }

    #[test]
    fn download_quota_exhausts_after_reserved_transfer() {
        let root = temp_root("quota");
        std::fs::write(root.join("note.txt"), b"hello share").expect("write file");
        let state = test_state(root);

        let link = state
            .create_share_link(
                "note.txt",
                "note.txt",
                ShareKind::File,
                ShareExpiry::Hour1,
                Some(1),
                false,
            )
            .expect("create link");

        match state.check_share_access(&link.token) {
            ShareAccess::Active(active) => {
                assert_eq!(active.download_count, 0);
                assert_eq!(active.remaining_downloads(), Some(1));
            }
            other => panic!("expected active share, got {:?}", other),
        }

        match state.begin_share_transfer(&link.token) {
            ShareAccess::Active(active) => assert_eq!(active.download_count, 1),
            other => panic!("expected first transfer to succeed, got {:?}", other),
        }

        assert!(matches!(
            state.begin_share_transfer(&link.token),
            ShareAccess::Exhausted
        ));
        assert!(matches!(
            state.check_share_access(&link.token),
            ShareAccess::Exhausted
        ));
        // Exhausted links disappear from the active list but keep answering 410.
        assert!(state.list_share_links().is_empty());
    }

    #[test]
    fn unlimited_share_never_exhausts() {
        let root = temp_root("unlimited");
        std::fs::write(root.join("a.txt"), b"x").expect("write file");
        let state = test_state(root);
        let link = state
            .create_share_link(
                "a.txt",
                "a.txt",
                ShareKind::File,
                ShareExpiry::UntilStop,
                None,
                false,
            )
            .expect("create link");
        for _ in 0..5 {
            assert!(matches!(
                state.begin_share_transfer(&link.token),
                ShareAccess::Active(_)
            ));
        }
        assert_eq!(state.list_share_links().len(), 1);
        assert_eq!(state.list_share_links()[0].download_count, 5);
    }

    #[test]
    fn revoked_token_reports_not_found_and_listing_drops_it() {
        let root = temp_root("revoke");
        std::fs::write(root.join("a.txt"), b"x").expect("write file");
        let state = test_state(root);
        let link = state
            .create_share_link(
                "a.txt",
                "a.txt",
                ShareKind::File,
                ShareExpiry::Hour1,
                None,
                false,
            )
            .expect("create link");
        assert_eq!(state.list_share_links().len(), 1);
        assert!(state.revoke_share_link(&link.token));
        assert!(matches!(
            state.check_share_access(&link.token),
            ShareAccess::NotFound
        ));
        assert!(!state.revoke_share_link(&link.token));
    }

    #[test]
    fn identical_active_share_is_reused_instead_of_duplicated() {
        let root = temp_root("dedupe");
        std::fs::write(root.join("a.txt"), b"x").expect("write file");
        let state = test_state(root);
        let first = state
            .create_share_link(
                "a.txt",
                "a.txt",
                ShareKind::File,
                ShareExpiry::Hour1,
                Some(1),
                false,
            )
            .expect("first link");
        let second = state
            .create_share_link(
                "a.txt",
                "a.txt",
                ShareKind::File,
                ShareExpiry::Hour1,
                Some(1),
                false,
            )
            .expect("second link");
        assert_eq!(first.token, second.token);
        assert_eq!(state.list_share_links().len(), 1);
    }

    #[test]
    fn tokens_are_long_and_unique() {
        let a = random_share_token();
        let b = random_share_token();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn traversal_paths_are_rejected_inside_share_scope() {
        let root = temp_root("traversal");
        std::fs::create_dir(root.join("shared")).expect("mkdir shared");
        std::fs::write(root.join("secret.txt"), b"secret").expect("write secret");
        std::fs::write(root.join("shared").join("ok.txt"), b"ok").expect("write ok");

        assert!(resolve_within_share(&root.join("shared"), "../secret.txt").is_err());
        assert!(resolve_within_share(&root.join("shared"), "/etc/passwd").is_err());
        assert!(matches!(
            resolve_within_share(&root.join("shared"), "ok.txt"),
            Ok(ref path) if path.ends_with("ok.txt")
        ));

        assert!(resolve_safe_path(&root, "../secret.txt").is_err());
        assert!(resolve_safe_path(&root, "..\\..\\etc").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_entries_cannot_be_shared_or_traversed() {
        use std::os::unix::fs::symlink;

        let root = temp_root("symlink");
        std::fs::create_dir(root.join("shared")).expect("mkdir shared");
        std::fs::write(root.join("outside.txt"), b"outside").expect("write outside");
        symlink(root.join("outside.txt"), root.join("shared").join("link.txt"))
            .expect("create symlink");

        assert!(resolve_within_share(&root.join("shared"), "link.txt").is_err());

        let meta = std::fs::symlink_metadata(root.join("shared").join("link.txt"))
            .expect("symlink metadata");
        assert!(meta.file_type().is_symlink());
    }

    #[test]
    fn share_folder_page_escapes_file_names() {
        let root = temp_root("escape");
        std::fs::create_dir(root.join("docs")).expect("mkdir docs");
        std::fs::write(root.join("docs").join("<script>alert.txt"), b"x")
            .expect("write hostile name");

        let state = test_state(root.clone());
        let link = state
            .create_share_link(
                "docs",
                "docs",
                ShareKind::Folder,
                ShareExpiry::Hour1,
                None,
                false,
            )
            .expect("create link");
        let page = render_share_folder_page(&link, &root.join("docs"), &root.join("docs"), "");
        assert!(!page.contains("<script>alert.txt"));
        assert!(page.contains("&lt;script&gt;alert.txt"));
    }

    #[test]
    fn encoded_traversal_variants_are_rejected() {
        let root = temp_root("encoded-traversal");
        std::fs::write(root.join("inner.txt"), b"x").expect("write inner");

        assert!(resolve_safe_path(&root, "../../etc/passwd").is_err());
        // The decoder runs before us; the sanitizer must still refuse anything
        // that decodes into a parent segment.
        assert!(sanitize_subpath("../../etc/passwd").is_err());
        assert!(sanitize_subpath("..\\..\\windows\\win.ini").is_err());
        assert!(sanitize_subpath("./ok/../escape").is_err());
        // Percent-encoded separators arrive already decoded by the query
        // extractor; undecoded ones are a literal file name and stay contained.
        let encoded = sanitize_subpath("..%2F..%2Fetc").expect("literal segment");
        assert!(!encoded.components().any(|c| matches!(c, Component::ParentDir)));
        assert!(sanitize_upload_rel_path("../evil.txt").is_err());
        assert!(sanitize_upload_rel_path("a/../../evil.txt").is_err());
        assert!(resolve_non_symlink_existing_string(&root, "../../etc/passwd").is_err());
    }

    fn resolve_non_symlink_existing_string(root: &Path, raw: &str) -> Result<(), String> {
        resolve_non_symlink_existing(&VirtualMount::from_paths(&[root.to_path_buf()]), raw)
            .map(|_| ())
            .map_err(|_| "rejected".to_string())
    }

    #[test]
    fn mount_names_stay_unique() {
        let base = temp_root("mount-names");
        let one = base.join("one/Documents");
        let two = base.join("two/Documents");
        std::fs::create_dir_all(&one).expect("mkdir one");
        std::fs::create_dir_all(&two).expect("mkdir two");

        let mounts = VirtualMount::from_paths(&[one, two]);
        assert_eq!(mounts[0].name, "Documents");
        assert_eq!(mounts[1].name, "Documents (2)");
    }

    #[test]
    fn virtual_paths_resolve_inside_their_own_mount() {
        let base = temp_root("mount-resolve");
        let pictures = base.join("Pictures");
        let media = base.join("Media");
        std::fs::create_dir_all(&pictures).expect("mkdir pictures");
        std::fs::create_dir_all(&media).expect("mkdir media");
        std::fs::write(pictures.join("a.txt"), b"a").expect("write a");
        std::fs::write(media.join("b.txt"), b"b").expect("write b");

        let mounts = VirtualMount::from_paths(&[pictures.clone(), media.clone()]);

        let resolved = resolve_virtual_path(&mounts, "Media/b.txt").expect("resolve mount path");
        assert_eq!(resolved.mount_index, 1);
        assert_eq!(
            resolved.target,
            std::fs::canonicalize(media.join("b.txt")).expect("canonical media file")
        );
        assert_eq!(virtual_path(&mounts, 1, "b.txt"), "Media/b.txt");

        // Crossing from one mount into another stays blocked, and unknown
        // mount names never fall back to the primary root.
        assert!(resolve_virtual_path(&mounts, "Media/../Pictures/a.txt").is_err());
        assert!(resolve_virtual_path(&mounts, "Elsewhere/a.txt").is_err());

        // A single mount keeps the historical unprefixed paths.
        let single = VirtualMount::from_paths(&[pictures.clone()]);
        let plain = resolve_virtual_path(&single, "a.txt").expect("resolve single mount");
        assert_eq!(
            plain.target,
            std::fs::canonicalize(pictures.join("a.txt")).expect("canonical picture")
        );
        assert_eq!(virtual_path(&single, 0, "a.txt"), "a.txt");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_refused_by_safe_path() {
        use std::os::unix::fs::symlink;

        let root = temp_root("symlink-escape");
        let outside = root.parent().expect("parent").join(format!(
            "xshared-outside-{}",
            Uuid::new_v4()
        ));
        std::fs::write(&outside, b"outside").expect("write outside");
        symlink(&outside, root.join("escape.txt")).expect("create symlink");

        assert!(resolve_safe_path(&root, "escape.txt").is_err());
        assert!(resolve_non_symlink_existing_string(&root, "escape.txt").is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UA_IPHONE_SAFARI: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Mobile/15E148 Safari/604.1";
    const UA_IPAD_SAFARI: &str = "Mozilla/5.0 (iPad; CPU OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Mobile/15E148 Safari/604.1";
    const UA_MAC_SAFARI: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15";
    const UA_WINDOWS_CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
    const UA_MAC_CHROME: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
    const UA_WINDOWS_EDGE: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36 Edg/124.0.2478.80";
    const UA_ANDROID_CHROME: &str = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Mobile Safari/537.36";
    const UA_LINUX_FIREFOX: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:125.0) Gecko/20100101 Firefox/125.0";
    const UA_IPHONE_FIREFOX: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) FxiOS/125.0 Mobile/15E148 Safari/605.1.15";
    const UA_WINDOWS_OPERA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/123.0.0.0 Safari/537.36 OPR/109.0.0.0";
    const UA_CHROMEOS_CHROME: &str = "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

    #[test]
    fn dav_paths_strip_prefix_and_reject_traversal() {
        assert_eq!(dav_path_from_uri("/dav").unwrap(), "");
        assert_eq!(
            dav_path_from_uri("/dav/Photos/a%20b.jpg").unwrap(),
            "Photos/a b.jpg"
        );
        assert!(dav_path_from_uri("/dav/%2e%2e/secret").is_err());
        assert!(dav_path_from_uri("/dav/a/../../etc").is_err());
    }

    #[test]
    fn dav_hrefs_are_percent_encoded() {
        assert_eq!(dav_href("", true), "/dav/");
        assert_eq!(dav_href("Photos", true), "/dav/Photos/");
        assert_eq!(dav_href("Photos/a b.jpg", false), "/dav/Photos/a%20b.jpg");
    }

    #[test]
    fn dav_destination_header_is_parsed() {
        use axum::http::HeaderValue;
        let mut headers = HeaderMap::new();
        assert!(dav_destination_path(&headers).is_none());
        headers.insert(
            "destination",
            HeaderValue::from_static("https://192.168.1.2:8787/dav/Photos/x.jpg"),
        );
        assert_eq!(dav_destination_path(&headers).as_deref(), Some("Photos/x.jpg"));
        headers.insert("destination", HeaderValue::from_static("/dav/moved y.txt"));
        assert_eq!(dav_destination_path(&headers).as_deref(), Some("moved y.txt"));
    }

    #[test]
    fn dav_basic_auth_reads_password_only() {
        use axum::http::HeaderValue;
        use base64::Engine;
        let token = base64::engine::general_purpose::STANDARD.encode("user:s3cret");
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Basic {}", token)).unwrap(),
        );
        assert_eq!(basic_auth_password(&headers).as_deref(), Some("s3cret"));
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer nope"));
        assert!(basic_auth_password(&headers).is_none());
    }

    #[test]
    fn dav_entry_xml_marks_collections_and_escapes_names() {
        let xml = dav_entry_xml(
            "/dav/a%20b/",
            "a & b",
            true,
            0,
            None,
            "httpd/unix-directory",
        );
        assert!(xml.contains("<D:collection/>"));
        assert!(xml.contains("a &amp; b"));
    }


    #[test]
    fn iphone_safari_is_ios_not_macos() {
        let meta = parse_user_agent_meta(UA_IPHONE_SAFARI);
        assert_eq!(meta.os_kind, OsKind::Ios);
        assert_eq!(meta.browser_kind, BrowserKind::Safari);
        assert_eq!(parse_user_agent_label(UA_IPHONE_SAFARI), "iPhone · Safari");
    }

    #[test]
    fn ipad_safari_is_ipados_not_macos() {
        let meta = parse_user_agent_meta(UA_IPAD_SAFARI);
        assert_eq!(meta.os_kind, OsKind::Ipados);
        assert_eq!(meta.browser_kind, BrowserKind::Safari);
        assert_eq!(parse_user_agent_label(UA_IPAD_SAFARI), "iPad · Safari");
    }

    #[test]
    fn mac_safari_is_macos_safari() {
        let meta = parse_user_agent_meta(UA_MAC_SAFARI);
        assert_eq!(meta.os_kind, OsKind::Macos);
        assert_eq!(meta.browser_kind, BrowserKind::Safari);
        assert_eq!(parse_user_agent_label(UA_MAC_SAFARI), "macOS · Safari");
    }

    #[test]
    fn windows_chrome_is_not_safari() {
        let meta = parse_user_agent_meta(UA_WINDOWS_CHROME);
        assert_eq!(meta.os_kind, OsKind::Windows);
        assert_eq!(meta.browser_kind, BrowserKind::Chrome);
        assert_eq!(parse_user_agent_label(UA_WINDOWS_CHROME), "Windows · Chrome");
    }

    #[test]
    fn mac_chrome_is_not_safari() {
        let meta = parse_user_agent_meta(UA_MAC_CHROME);
        assert_eq!(meta.os_kind, OsKind::Macos);
        assert_eq!(meta.browser_kind, BrowserKind::Chrome);
    }

    #[test]
    fn windows_edge_wins_over_chrome_and_safari() {
        let meta = parse_user_agent_meta(UA_WINDOWS_EDGE);
        assert_eq!(meta.os_kind, OsKind::Windows);
        assert_eq!(meta.browser_kind, BrowserKind::Edge);
        assert_eq!(parse_user_agent_label(UA_WINDOWS_EDGE), "Windows · Edge");
    }

    #[test]
    fn android_chrome_is_not_linux() {
        let meta = parse_user_agent_meta(UA_ANDROID_CHROME);
        assert_eq!(meta.os_kind, OsKind::Android);
        assert_eq!(meta.browser_kind, BrowserKind::Chrome);
        assert_eq!(parse_user_agent_label(UA_ANDROID_CHROME), "Android · Chrome");
    }

    #[test]
    fn linux_firefox_is_linux_firefox() {
        let meta = parse_user_agent_meta(UA_LINUX_FIREFOX);
        assert_eq!(meta.os_kind, OsKind::Linux);
        assert_eq!(meta.browser_kind, BrowserKind::Firefox);
        assert_eq!(parse_user_agent_label(UA_LINUX_FIREFOX), "Linux · Firefox");
    }

    #[test]
    fn ios_firefox_uses_fxios_token() {
        let meta = parse_user_agent_meta(UA_IPHONE_FIREFOX);
        assert_eq!(meta.os_kind, OsKind::Ios);
        assert_eq!(meta.browser_kind, BrowserKind::Firefox);
    }

    #[test]
    fn windows_opera_wins_over_chrome() {
        let meta = parse_user_agent_meta(UA_WINDOWS_OPERA);
        assert_eq!(meta.os_kind, OsKind::Windows);
        assert_eq!(meta.browser_kind, BrowserKind::Opera);
    }

    #[test]
    fn chromeos_maps_to_linux_kind() {
        let meta = parse_user_agent_meta(UA_CHROMEOS_CHROME);
        assert_eq!(meta.os_kind, OsKind::Linux);
        assert_eq!(meta.browser_kind, BrowserKind::Chrome);
        assert_eq!(parse_user_agent_label(UA_CHROMEOS_CHROME), "ChromeOS · Chrome");
    }

    #[test]
    fn cli_clients_are_detected() {
        assert_eq!(
            parse_user_agent_meta("curl/8.4.0").browser_kind,
            BrowserKind::Cli
        );
        assert_eq!(parse_user_agent_label("curl/8.4.0"), "CLI · curl");
        assert_eq!(parse_user_agent_meta("Wget/1.21.4").browser_kind, BrowserKind::Cli);
        assert_eq!(parse_user_agent_label("HTTPie/3.2.2"), "CLI · HTTPie");
        assert_eq!(parse_user_agent_meta("wget/1.21").os_kind, OsKind::Unknown);
    }

    #[test]
    fn empty_user_agent_falls_back_to_browser_client() {
        let meta = parse_user_agent_meta("");
        assert_eq!(meta.os_kind, OsKind::Unknown);
        assert_eq!(meta.browser_kind, BrowserKind::Browser);
        assert_eq!(parse_user_agent_label("   "), "Browser Client");
    }

    #[test]
    fn os_and_browser_kinds_serialize_as_snake_case() {
        assert_eq!(serde_json::to_string(&OsKind::Ipados).unwrap(), "\"ipados\"");
        assert_eq!(serde_json::to_string(&OsKind::Macos).unwrap(), "\"macos\"");
        assert_eq!(
            serde_json::to_string(&BrowserKind::Cli).unwrap(),
            "\"cli\""
        );
        let dto = ConnectedClientDto {
            client_id: "127.0.0.1|iPad · Safari".to_string(),
            ip: "127.0.0.1".to_string(),
            device_label: "iPad · Safari".to_string(),
            os_kind: OsKind::Ipados,
            browser_kind: BrowserKind::Safari,
            connected_at: "10:00:00".to_string(),
            last_seen_at: "10:00:00".to_string(),
            uploaded_bytes: 0,
            downloaded_bytes: 0,
            sse_active: false,
            blocked: false,
        };
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["os_kind"], "ipados");
        assert_eq!(json["browser_kind"], "safari");
        assert_eq!(json["device_label"], "iPad · Safari");
    }

    #[test]
    fn interface_kind_codes_cover_known_adapters() {
        assert_eq!(classify_interface_kind_code("en0", "192.168.1.10"), "wifi");
        assert_eq!(classify_interface_kind_code("wlan0", "192.168.1.11"), "wifi");
        assert_eq!(classify_interface_kind_code("en1", "10.0.0.5"), "ethernet");
        assert_eq!(classify_interface_kind_code("eth0", "10.0.0.6"), "ethernet");
        assert_eq!(classify_interface_kind_code("utun3", "10.8.0.2"), "vpn");
        assert_eq!(classify_interface_kind_code("tailscale0", "100.64.0.3"), "vpn");
        assert_eq!(classify_interface_kind_code("wg0", "10.9.0.1"), "vpn");
        assert_eq!(classify_interface_kind_code("bridge100", "192.168.64.1"), "hotspot");
        assert_eq!(classify_interface_kind_code("docker0", "172.17.0.1"), "hotspot");
        assert_eq!(classify_interface_kind_code("p2p0", "169.254.1.1"), "lan");
        assert_eq!(classify_interface_kind_code("Primary", "192.168.1.10"), "lan");
    }

    #[test]
    fn interface_kind_label_is_preserved() {
        assert_eq!(classify_interface_kind("en0", "192.168.1.10"), "Wi-Fi / LAN");
        assert_eq!(classify_interface_kind("utun4", "10.8.0.2"), "VPN");
        assert_eq!(classify_interface_kind("zt0", "10.1.0.2"), "ZeroTier");
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower_service::Service;

    fn app_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xshared-sec-{}-{}", tag, Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create test root");
        std::fs::write(dir.join("hello.txt"), b"hello").expect("write fixture");
        dir
    }

    fn app_state(root: PathBuf, mode: AccessMode, password: Option<&str>) -> Arc<SharedServerState> {
        SharedServerState::new(ServerConfig {
            mounts: VirtualMount::from_paths(&[root]),
            port: 0,
            bind_ip: Some("127.0.0.1".to_string()),
            password: password.map(|p| p.to_string()),
            access_mode: mode,
            allow_delete: false,
            trash_enabled: false,
            upload_conflict: UploadConflict::Rename,
            speed_limit_kbps: 0,
            dlna_enabled: false,
            dlna_port: 8200,
        })
    }

    async fn send(app: Router, request: Request<Body>) -> Response {
        let mut app = app;
        app.call(request).await.expect("router never fails")
    }

    fn json_post(uri: &str, body: &str) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "localhost:8787")
            .body(Body::from(body.to_string()))
            .expect("build request")
    }

    fn search_get(uri: &str) -> Request<Body> {
        Request::builder()
            .uri(uri)
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .expect("build request")
    }

    async fn search_json(app: Router, uri: &str) -> (StatusCode, serde_json::Value) {
        let response = send(app, search_get(uri)).await;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read body");
        let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, value)
    }

    #[tokio::test]
    async fn index_carries_strict_security_headers() {
        let state = app_state(app_root("headers"), AccessMode::ReadWrite, None);
        let app = build_router(state);
        let request = Request::builder()
            .uri("/")
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .expect("build request");
        let response = send(app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert_eq!(
            headers.get(header::CONTENT_SECURITY_POLICY).and_then(|v| v.to_str().ok()),
            Some(CONTENT_SECURITY_POLICY)
        );
        assert_eq!(headers.get(header::X_FRAME_OPTIONS).and_then(|v| v.to_str().ok()), Some("SAMEORIGIN"));
        assert_eq!(headers.get(header::REFERRER_POLICY).and_then(|v| v.to_str().ok()), Some("no-referrer"));
        assert_eq!(headers.get(header::X_CONTENT_TYPE_OPTIONS).and_then(|v| v.to_str().ok()), Some("nosniff"));
    }

    #[tokio::test]
    async fn index_keeps_csp_after_blocked_ip_response() {
        let state = app_state(app_root("blocked-html"), AccessMode::ReadWrite, None);
        state.blocked_ips.write().expect("lock").insert("127.0.0.1".to_string());
        let app = build_router(state);
        let request = Request::builder()
            .uri("/")
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .expect("build request");
        let response = send(app, request).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(response.headers().contains_key(header::CONTENT_SECURITY_POLICY));
    }

    #[tokio::test]
    async fn read_only_mode_rejects_mutating_endpoints() {
        let state = app_state(app_root("read-only"), AccessMode::ReadOnly, None);
        let app = build_router(state);

        let mkdir = send(app.clone(), json_post("/api/mkdir", r#"{"name":"n","path":""}"#)).await;
        assert_eq!(mkdir.status(), StatusCode::FORBIDDEN);

        let clipboard = send(
            app.clone(),
            json_post("/api/clipboard", r#"{"text":"nope"}"#),
        )
        .await;
        assert_eq!(clipboard.status(), StatusCode::FORBIDDEN);

        let delete = Request::builder()
            .method("DELETE")
            .uri("/api/delete?path=hello.txt")
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .expect("build request");
        assert_eq!(send(app.clone(), delete).await.status(), StatusCode::FORBIDDEN);

        let rename = send(
            app,
            json_post("/api/rename", r#"{"path":"hello.txt","new_name":"bye.txt"}"#),
        )
        .await;
        assert_eq!(rename.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn drop_box_mode_rejects_non_upload_mutations() {
        let state = app_state(app_root("drop-box"), AccessMode::DropBox, None);
        let app = build_router(state);

        let mkdir = send(app.clone(), json_post("/api/mkdir", r#"{"name":"n","path":""}"#)).await;
        assert_eq!(mkdir.status(), StatusCode::FORBIDDEN);

        let share = send(app.clone(), json_post("/api/share", r#"{"path":"hello.txt"}"#)).await;
        assert_eq!(share.status(), StatusCode::FORBIDDEN);

        let clipboard = send(app, json_post("/api/clipboard", r#"{"text":"nope"}"#)).await;
        assert_eq!(clipboard.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn trash_moves_restores_and_empties() {
        let root = app_root("trash");
        std::fs::create_dir_all(root.join("sub")).expect("create sub");
        std::fs::write(root.join("sub/nested.txt"), b"nested").expect("write nested");
        let state = app_state(root.clone(), AccessMode::ReadWrite, None);
        {
            let mut cfg = state.config.write().expect("lock");
            cfg.allow_delete = true;
            cfg.trash_enabled = true;
        }
        let app = build_router(state.clone());

        let delete = Request::builder()
            .method("DELETE")
            .uri("/api/delete?path=sub/nested.txt")
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .expect("build request");
        assert_eq!(send(app.clone(), delete).await.status(), StatusCode::OK);
        assert!(!root.join("sub/nested.txt").exists());

        let items = trash_entries(&root);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].rel, "sub/nested.txt");
        let stored = items[0].name.clone();

        let restore = send(
            app.clone(),
            json_post(
                "/api/trash/restore",
                &format!(r#"{{"path":"","name":"{}"}}"#, stored),
            ),
        )
        .await;
        assert_eq!(restore.status(), StatusCode::OK);
        assert_eq!(
            std::fs::read_to_string(root.join("sub/nested.txt")).expect("restored"),
            "nested"
        );
        assert!(trash_entries(&root).is_empty());

        let nested = Request::builder()
            .method("DELETE")
            .uri("/api/delete?path=sub")
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .expect("build request");
        assert_eq!(send(app.clone(), nested).await.status(), StatusCode::OK);
        assert_eq!(trash_entries(&root).len(), 1);

        let empty = send(app, json_post("/api/trash/empty", r#"{"path":""}"#)).await;
        assert_eq!(empty.status(), StatusCode::OK);
        assert!(trash_entries(&root).is_empty());
    }

    #[test]
    fn thumb_cache_stays_bounded() {
        let mut cache = ThumbCache::default();
        let megabyte = vec![0u8; 1024 * 1024];
        for i in 0..64 {
            cache.insert(format!("k{}", i), megabyte.clone(), "image/jpeg");
        }
        assert!(cache.total <= THUMB_CACHE_MAX_BYTES);
        assert!(cache.order.len() <= THUMB_CACHE_MAX_ITEMS);
        assert!(cache.get("k63").is_some());
        assert!(cache.get("k0").is_none());
    }

    #[test]
    fn fs_event_dir_maps_and_filters_noise() {
        let single = vec![("Docs".to_string(), PathBuf::from("/share"))];
        assert_eq!(
            fs_event_dir(&single, Path::new("/share/a/b.txt")).as_deref(),
            Some("a")
        );
        assert_eq!(
            fs_event_dir(&single, Path::new("/share/top.txt")).as_deref(),
            Some("")
        );
        assert_eq!(
            fs_event_dir(&single, Path::new("/share/.xshared-trash/x")),
            None
        );
        assert_eq!(
            fs_event_dir(&single, Path::new("/share/.xshared-upload-abc.part")),
            None
        );
        assert_eq!(fs_event_dir(&single, Path::new("/elsewhere/x")), None);

        let multi = vec![
            ("Docs".to_string(), PathBuf::from("/a")),
            ("Media".to_string(), PathBuf::from("/b")),
        ];
        assert_eq!(
            fs_event_dir(&multi, Path::new("/b/pic/x.jpg")).as_deref(),
            Some("Media/pic")
        );
        assert_eq!(
            fs_event_dir(&multi, Path::new("/b/x.jpg")).as_deref(),
            Some("Media")
        );
    }

    #[test]
    fn image_thumb_is_small_jpeg() {
        let dir = std::env::temp_dir().join(format!("xshared-thumb-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let src = dir.join("wide.png");
        let img = image::RgbImage::from_fn(1280, 720, |x, y| image::Rgb([x as u8, y as u8, 40]));
        img.save(&src).expect("write png");

        let bytes = render_image_thumb(&src).expect("thumbnail");
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        let decoded = image::load_from_memory(&bytes).expect("decode jpeg");
        assert!(decoded.width() <= THUMB_MAX_EDGE);
        assert!(decoded.height() <= THUMB_MAX_EDGE);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn thumb_endpoint_serves_and_caches_jpeg() {
        let root = app_root("thumb");
        let img = image::RgbImage::from_fn(640, 360, |x, y| image::Rgb([x as u8, 20, y as u8]));
        img.save(root.join("wide.png")).expect("write png");
        let state = app_state(root, AccessMode::ReadWrite, None);
        let app = build_router(state.clone());

        for _ in 0..2 {
            let request = Request::builder()
                .uri("/api/thumb?path=wide.png")
                .header(header::HOST, "localhost:8787")
                .body(Body::empty())
                .expect("build request");
            let response = send(app.clone(), request).await;
            assert_eq!(response.status(), StatusCode::OK);
            let content_type = response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            assert!(content_type.starts_with("image/jpeg"), "{}", content_type);
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("body");
            assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        }
        assert_eq!(state.thumb_cache.lock().expect("lock").order.len(), 1);
    }

    #[test]
    fn upload_conflict_policy_picks_destination() {
        let dir = std::env::temp_dir().join(format!("xshared-conflict-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create test dir");
        std::fs::write(dir.join("a.txt"), b"old").expect("write fixture");

        let renamed = resolve_conflict_destination(&dir, "a.txt", UploadConflict::Rename)
            .expect("no error")
            .expect("rename path");
        assert_eq!(renamed.file_name().unwrap(), "a-1.txt");

        assert_eq!(
            resolve_conflict_destination(&dir, "a.txt", UploadConflict::Skip)
                .expect("no error"),
            None
        );

        let overwrite = resolve_conflict_destination(&dir, "a.txt", UploadConflict::Overwrite)
            .expect("no error")
            .expect("overwrite path");
        assert_eq!(overwrite, dir.join("a.txt"));
    }

    #[tokio::test]
    async fn clipboard_history_appends_pins_caps_and_clears() {
        let state = app_state(app_root("clipboard-history"), AccessMode::ReadWrite, None);
        let app = build_router(state.clone());

        for text in ["first snippet", "second snippet"] {
            let body = format!(r#"{{"text":"{}"}}"#, text);
            let response = send(app.clone(), json_post("/api/clipboard/history", &body)).await;
            assert_eq!(response.status(), StatusCode::OK);
        }

        let response = send(
            app.clone(),
            Request::builder()
                .uri("/api/clipboard/history")
                .header(header::HOST, "localhost:8787")
                .body(Body::empty())
                .expect("build request"),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read body");
        let payload: serde_json::Value = serde_json::from_slice(&bytes).expect("parse json");
        let items = payload["items"].as_array().expect("items").clone();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["text"], "second snippet");
        assert_eq!(items[0]["pinned"], false);
        let pinned_id = items[0]["id"].as_str().expect("id").to_string();

        let pin_body = format!(r#"{{"id":"{}","pinned":true}}"#, pinned_id);
        let pin = send(app.clone(), json_post("/api/clipboard/history/pin", &pin_body)).await;
        assert_eq!(pin.status(), StatusCode::OK);

        for _ in 0..MAX_CLIPBOARD_HISTORY {
            let response =
                send(app.clone(), json_post("/api/clipboard/history", r#"{"text":"filler"}"#)).await;
            assert_eq!(response.status(), StatusCode::OK);
        }
        let history = state.clipboard_history_snapshot();
        assert_eq!(history.len(), MAX_CLIPBOARD_HISTORY);
        assert!(history.iter().any(|e| e.id == pinned_id && e.pinned));

        let clear = send(app, json_post("/api/clipboard/history/clear", "{}")).await;
        assert_eq!(clear.status(), StatusCode::OK);
        assert!(state.clipboard_history_snapshot().is_empty());

        let read_only = app_state(app_root("clipboard-history-ro"), AccessMode::ReadOnly, None);
        let append = send(
            build_router(read_only),
            json_post("/api/clipboard/history", r#"{"text":"nope"}"#),
        )
        .await;
        assert_eq!(append.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn chunked_upload_resumes_and_finalizes() {
        let root = app_root("chunked");
        let state = app_state(root.clone(), AccessMode::ReadWrite, None);
        let app = build_router(state);

        let upload_id = Uuid::new_v4().to_string();
        let simple_id = Uuid::parse_str(&upload_id).unwrap().simple().to_string();
        let init_body = format!(
            r#"{{"upload_id":"{}","path":"","name":"hello.bin","size":11}}"#,
            upload_id
        );
        let response = send(app.clone(), json_post("/api/upload/init", &init_body)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let init: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(init["offset"], 0);

        let chunk = |offset: usize, query: &str, data: &'static str| {
            Request::builder()
                .method("PUT")
                .uri(format!(
                    "/api/upload/chunk?id={}&offset={}{}",
                    simple_id, offset, query
                ))
                .header(header::HOST, "localhost:8787")
                .body(Body::from(data))
                .expect("build request")
        };

        // A bad checksum writes nothing and leaves the offset untouched.
        let bad_sum = format!("&checksum={}", "0".repeat(64));
        let rejected = send(app.clone(), chunk(0, &bad_sum, "hello ")).await;
        assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);

        let first = send(app.clone(), chunk(0, "", "hello ")).await;
        assert_eq!(first.status(), StatusCode::OK);

        // A second init for the same id reports the committed offset.
        let resume = send(app.clone(), json_post("/api/upload/init", &init_body)).await;
        let body = axum::body::to_bytes(resume.into_body(), usize::MAX)
            .await
            .unwrap();
        let resumed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(resumed["offset"], 6);

        // Replaying the first chunk is rejected with the real offset.
        let stale = send(app.clone(), chunk(0, "", "hello ")).await;
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        let body = axum::body::to_bytes(stale.into_body(), usize::MAX)
            .await
            .unwrap();
        let stale: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(stale["offset"], 6);

        // Finishing early is refused.
        let early = Request::builder()
            .method("POST")
            .uri(format!("/api/upload/complete?id={}", simple_id))
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .expect("build request");
        assert_eq!(send(app.clone(), early).await.status(), StatusCode::CONFLICT);

        assert_eq!(
            send(app.clone(), chunk(6, "", "world")).await.status(),
            StatusCode::OK
        );

        let complete = Request::builder()
            .method("POST")
            .uri(format!("/api/upload/complete?id={}", simple_id))
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .expect("build request");
        assert_eq!(send(app, complete).await.status(), StatusCode::OK);
        assert_eq!(std::fs::read(root.join("hello.bin")).unwrap(), b"hello world");
        assert!(!root
            .join(format!(".xshared-upload-{}.part", simple_id))
            .exists());
    }

    #[tokio::test]
    async fn blocked_ip_gets_forbidden_on_api() {
        let state = app_state(app_root("block"), AccessMode::ReadWrite, None);
        state.blocked_ips.write().expect("lock").insert("127.0.0.1".to_string());
        let app = build_router(state);

        let list = Request::builder()
            .uri("/api/list")
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .expect("build request");
        assert_eq!(send(app, list).await.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn cross_origin_mutations_are_rejected_but_curl_is_allowed() {
        let state = app_state(app_root("origin"), AccessMode::ReadWrite, None);
        let app = build_router(state);

        let evil = Request::builder()
            .method("POST")
            .uri("/api/mkdir")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "localhost:8787")
            .header(header::ORIGIN, "https://evil.example")
            .body(Body::from(r#"{"name":"n","path":""}"#))
            .expect("build request");
        assert_eq!(send(app.clone(), evil).await.status(), StatusCode::FORBIDDEN);

        let evil_referer = Request::builder()
            .method("POST")
            .uri("/api/mkdir")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "localhost:8787")
            .header(header::REFERER, "https://evil.example/attack.html")
            .body(Body::from(r#"{"name":"n","path":""}"#))
            .expect("build request");
        assert_eq!(send(app.clone(), evil_referer).await.status(), StatusCode::FORBIDDEN);

        let same_origin = Request::builder()
            .method("POST")
            .uri("/api/mkdir")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "localhost:8787")
            .header(header::ORIGIN, "https://localhost:8787")
            .body(Body::from(r#"{"name":"n","path":""}"#))
            .expect("build request");
        assert_eq!(send(app.clone(), same_origin).await.status(), StatusCode::OK);

        // No Origin at all is how the desktop app and curl call us.
        let no_origin = json_post("/api/mkdir", r#"{"name":"n2","path":""}"#);
        assert_eq!(send(app, no_origin).await.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn traversal_requests_never_leave_the_root() {
        let state = app_state(app_root("traversal"), AccessMode::ReadWrite, None);
        let app = build_router(state);

        for raw in ["../../etc/passwd", "..%2F..%2Fetc%2Fpasswd", "%2e%2e/%2e%2e/etc/passwd"] {
            let uri = format!("/api/list?path={}", raw);
            let request = Request::builder()
                .uri(&uri)
                .header(header::HOST, "localhost:8787")
                .body(Body::empty())
                .expect("build request");
            let response = send(app.clone(), request).await;
            assert!(
                response.status() == StatusCode::BAD_REQUEST
                    || response.status() == StatusCode::FORBIDDEN,
                "{} should be rejected, got {}",
                raw,
                response.status()
            );
        }
    }

    #[tokio::test]
    async fn login_locks_out_after_repeated_failures() {
        let state = app_state(app_root("login"), AccessMode::ReadWrite, Some("s3cret"));
        let app = build_router(state.clone());
        let ip = "127.0.0.1";

        for attempt in 1..=LOGIN_MAX_FAILURES {
            let response = send(app.clone(), json_post("/api/login", r#"{"password":"wrong"}"#)).await;
            if attempt < LOGIN_MAX_FAILURES {
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            } else {
                assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
                assert!(response.headers().contains_key(header::RETRY_AFTER));
            }
        }

        // Locked out even with the right password, until the window passes.
        let locked = send(app.clone(), json_post("/api/login", r#"{"password":"s3cret"}"#)).await;
        assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(state.login_retry_after(ip, Instant::now()).is_some());

        // Simulate the window expiring.
        state
            .login_failures
            .write()
            .expect("lock")
            .insert(ip.to_string(), (LOGIN_MAX_FAILURES, Instant::now() - LOGIN_WINDOW - std::time::Duration::from_secs(1)));
        assert!(state.login_retry_after(ip, Instant::now()).is_none());
        let ok = send(app, json_post("/api/login", r#"{"password":"s3cret"}"#)).await;
        assert_eq!(ok.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn search_finds_nested_files_across_subfolders() {
        let root = app_root("search-nested");
        std::fs::create_dir_all(root.join("photos/trip/day-one")).expect("nested dirs");
        std::fs::write(root.join("photos/beach.jpg"), b"img").expect("write file");
        std::fs::write(root.join("photos/trip/day-one/sunset.jpg"), b"img").expect("write file");
        let state = app_state(root, AccessMode::ReadWrite, None);

        let (status, body) = search_json(build_router(state), "/api/search?q=jpg&path=").await;
        assert_eq!(status, StatusCode::OK);
        let names: Vec<&str> = body["entries"]
            .as_array()
            .expect("entries array")
            .iter()
            .filter_map(|e| e["rel_path"].as_str())
            .collect();
        assert!(!names.contains(&"hello.txt"));
        assert!(names.contains(&"photos/beach.jpg"));
        assert!(names.contains(&"photos/trip/day-one/sunset.jpg"));
        assert_eq!(body["truncated"], serde_json::json!(false));
    }

    #[tokio::test]
    async fn search_rejects_traversal_queries_and_paths() {
        let state = app_state(app_root("search-traversal"), AccessMode::ReadWrite, None);
        let app = build_router(state);

        // A traversal attempt inside q is just a literal string: no leak, no match.
        let (status, body) = search_json(app.clone(), "/api/search?q=../&path=").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["entries"].as_array().map(|a| a.len()), Some(0));

        // Traversal in path is sanitized by resolve_safe_path.
        let (status, _) = search_json(app, "/api/search?q=passwd&path=../../etc").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn search_skips_symlinks_that_point_outside_the_root() {
        let root = app_root("search-symlink");
        let outside = std::env::temp_dir().join(format!("xshared-outside-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&outside).expect("outside dir");
        std::fs::write(outside.join("secret-report.txt"), b"classified").expect("outside file");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, root.join("escape-link")).expect("symlink");
        let state = app_state(root, AccessMode::ReadWrite, None);

        let (status, body) = search_json(build_router(state), "/api/search?q=secret&path=").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["entries"].as_array().map(|a| a.len()), Some(0));
    }

    #[tokio::test]
    async fn search_is_forbidden_in_drop_box_mode() {
        let root = app_root("search-dropbox");
        std::fs::create_dir_all(root.join("nested")).expect("nested dir");
        std::fs::write(root.join("nested/hidden.txt"), b"x").expect("write file");
        let state = app_state(root, AccessMode::DropBox, None);

        let (status, _) = search_json(build_router(state), "/api/search?q=hidden&path=").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[test]
    fn search_respects_depth_and_entry_caps() {
        let root = std::env::temp_dir().join(format!("xshared-search-caps-{}", Uuid::new_v4()));
        let mut deep = root.clone();
        // Ten levels down, deeper than MAX_SEARCH_DEPTH.
        for level in 0..10 {
            deep = deep.join(format!("lvl{}", level));
        }
        std::fs::create_dir_all(&deep).expect("deep dirs");
        std::fs::write(deep.join("deep-target.txt"), b"x").expect("deep file");
        std::fs::write(root.join("shallow-target.txt"), b"x").expect("shallow file");

        let canonical_root = std::fs::canonicalize(&root).expect("canonical root");
        let (results, truncated) =
            search_entries(&canonical_root, &canonical_root, "target", MAX_SEARCH_DEPTH, 10_000, 200);
        let paths: Vec<&str> = results.iter().map(|e| e.rel_path.as_str()).collect();
        assert!(paths.contains(&"shallow-target.txt"));
        assert!(!paths.contains(&"lvl0/lvl1/lvl2/lvl3/lvl4/lvl5/lvl6/lvl7/lvl8/lvl9/deep-target.txt"));
        assert!(!truncated);

        let (capped, truncated) =
            search_entries(&canonical_root, &canonical_root, "target", MAX_SEARCH_DEPTH, 1, 200);
        assert!(capped.len() <= 1);
        assert!(truncated);

        let (result_capped, truncated) =
            search_entries(&canonical_root, &canonical_root, "lvl", MAX_SEARCH_DEPTH, 10_000, 2);
        assert_eq!(result_capped.len(), 2);
        assert!(truncated);
    }

    #[test]
    fn origin_matching_handles_ports_and_ports_missing() {
        assert!(origin_matches_host("https://localhost:8787", Some("localhost:8787")));
        assert!(!origin_matches_host("https://localhost:8787", Some("localhost:9999")));
        assert!(!origin_matches_host("https://evil.example", Some("localhost:8787")));
        assert!(!origin_matches_host("null", Some("localhost:8787")));
        assert!(!origin_matches_host("file:///etc/passwd", None));
    }
}
