//! Human-readable formatting helpers for sizes, rates and device labels.

use std::time::Duration;

use crate::server::{BrowserKind, OsKind};

pub(crate) fn format_transfer_rate(kbps: f64) -> String {
    let v = if kbps.is_finite() && kbps > 0.0 { kbps } else { 0.0 };
    if v >= 1024.0 * 1024.0 {
        format!("{:.2} GB/s", v / (1024.0 * 1024.0))
    } else if v >= 1024.0 {
        format!("{:.2} MB/s", v / 1024.0)
    } else {
        format!("{:.1} KB/s", v)
    }
}

pub(crate) fn format_total_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{} B", bytes)
    } else {
        format!("{:.1} {}", val, UNITS[idx])
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpeedUnit {
    Kbps,
    Mbps,
}

impl SpeedUnit {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Kbps => "KB/s",
            Self::Mbps => "MB/s",
        }
    }
}

pub(crate) fn format_speed_limit_badge(kbps: u64) -> String {
    if kbps >= 1024 && kbps % 1024 == 0 {
        format!("{} MB/s", kbps / 1024)
    } else if kbps >= 1024 {
        format!("{:.1} MB/s", kbps as f64 / 1024.0)
    } else {
        format!("{} KB/s", kbps)
    }
}

pub(crate) fn format_uptime(dur: Duration) -> String {
    let total_secs = dur.as_secs();
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    format!("{:02}:{:02}:{:02}", hours, mins, secs)
}

pub(crate) fn format_bytes_compact(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.1} TB", b / TB)
    } else if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub(crate) fn os_icon_name(kind: OsKind) -> &'static str {
    match kind {
        OsKind::Macos => "brand-apple",
        OsKind::Ios | OsKind::Ipados => "brand-apple",
        OsKind::Windows => "brand-windows",
        OsKind::Android => "brand-android",
        OsKind::Linux => "brand-ubuntu",
        OsKind::Unknown => "device-desktop",
    }
}

pub(crate) fn browser_icon_name(kind: BrowserKind) -> &'static str {
    match kind {
        BrowserKind::Safari => "brand-safari",
        BrowserKind::Chrome => "brand-chrome",
        BrowserKind::Firefox => "brand-firefox",
        BrowserKind::Edge => "brand-edge",
        BrowserKind::Cli => "terminal",
        BrowserKind::Opera | BrowserKind::Browser => "world",
    }
}

pub(crate) fn interface_icon_name(kind: &str) -> &'static str {
    match kind {
        "wifi" => "wifi",
        "ethernet" => "plug-connected",
        "vpn" => "shield-lock",
        "hotspot" => "access-point",
        _ => "server",
    }
}
