use eframe::egui::{self, Color32};

pub fn color_to_hex(c: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
}

pub fn tabler_svg_bytes(name: &str, color: Color32) -> Vec<u8> {
    let raw = match name {
        "folder" => include_str!("../assets/tabler/folder.svg"),
        "folder-open" => include_str!("../assets/tabler/folder-open.svg"),
        "folder-plus" => include_str!("../assets/tabler/folder-plus.svg"),
        "file" => include_str!("../assets/tabler/file.svg"),
        "file-text" => include_str!("../assets/tabler/file-text.svg"),
        "file-zip" => include_str!("../assets/tabler/file-zip.svg"),
        "file-code" => include_str!("../assets/tabler/file-code.svg"),
        "photo" => include_str!("../assets/tabler/photo.svg"),
        "video" => include_str!("../assets/tabler/video.svg"),
        "music" => include_str!("../assets/tabler/music.svg"),
        "download" => include_str!("../assets/tabler/download.svg"),
        "upload" => include_str!("../assets/tabler/upload.svg"),
        "cloud-upload" => include_str!("../assets/tabler/cloud-upload.svg"),
        "trash" => include_str!("../assets/tabler/trash.svg"),
        "refresh" => include_str!("../assets/tabler/refresh.svg"),
        "search" => include_str!("../assets/tabler/search.svg"),
        "lock" => include_str!("../assets/tabler/lock.svg"),
        "lock-open" => include_str!("../assets/tabler/lock-open.svg"),
        "key" => include_str!("../assets/tabler/key.svg"),
        "sun" => include_str!("../assets/tabler/sun.svg"),
        "moon" => include_str!("../assets/tabler/moon.svg"),
        "device-desktop" => include_str!("../assets/tabler/device-desktop.svg"),
        "copy" => include_str!("../assets/tabler/copy.svg"),
        "check" => include_str!("../assets/tabler/check.svg"),
        "x" => include_str!("../assets/tabler/x.svg"),
        "chevron-right" => include_str!("../assets/tabler/chevron-right.svg"),
        "arrow-up" => include_str!("../assets/tabler/arrow-up.svg"),
        "arrow-down" => include_str!("../assets/tabler/arrow-down.svg"),
        "wifi" => include_str!("../assets/tabler/wifi.svg"),
        "server" => include_str!("../assets/tabler/server.svg"),
        "eye" => include_str!("../assets/tabler/eye.svg"),
        "eye-off" => include_str!("../assets/tabler/eye-off.svg"),
        "logout" => include_str!("../assets/tabler/logout.svg"),
        "alert-circle" => include_str!("../assets/tabler/alert-circle.svg"),
        "circle-check" => include_str!("../assets/tabler/circle-check.svg"),
        "player-play" => include_str!("../assets/tabler/player-play.svg"),
        "player-stop" => include_str!("../assets/tabler/player-stop.svg"),
        "terminal" => include_str!("../assets/tabler/terminal.svg"),
        "settings" => include_str!("../assets/tabler/settings.svg"),
        "adjustments" => include_str!("../assets/tabler/adjustments.svg"),
        "language" => include_str!("../assets/tabler/language.svg"),
        "world" => include_str!("../assets/tabler/world.svg"),
        "arrows-transfer-up-down" => include_str!("../assets/tabler/arrows-transfer-up-down.svg"),
        "activity" => include_str!("../assets/tabler/activity.svg"),
        "qrcode" => include_str!("../assets/tabler/qrcode.svg"),
        "chevron-down" => include_str!("../assets/tabler/chevron-down.svg"),
        "chevron-up" => include_str!("../assets/tabler/chevron-up.svg"),
        "info-circle" => include_str!("../assets/tabler/info-circle.svg"),
        "brand-github" => include_str!("../assets/tabler/brand-github.svg"),
        "gauge" => include_str!("../assets/tabler/gauge.svg"),
        "dashboard" => include_str!("../assets/tabler/dashboard.svg"),
        "clock" => include_str!("../assets/tabler/clock.svg"),
        "clipboard" | "clipboard-text" => include_str!("../assets/tabler/clipboard.svg"),
        "users" => include_str!("../assets/tabler/users.svg"),
        "brand-apple" => include_str!("../assets/tabler/brand-apple.svg"),
        "brand-windows" => include_str!("../assets/tabler/brand-windows.svg"),
        "brand-android" => include_str!("../assets/tabler/brand-android.svg"),
        "brand-ubuntu" => include_str!("../assets/tabler/brand-ubuntu.svg"),
        "device-mobile" => include_str!("../assets/tabler/device-mobile.svg"),
        "device-laptop" => include_str!("../assets/tabler/device-laptop.svg"),
        "brand-safari" => include_str!("../assets/tabler/brand-safari.svg"),
        "brand-chrome" => include_str!("../assets/tabler/brand-chrome.svg"),
        "brand-firefox" => include_str!("../assets/tabler/brand-firefox.svg"),
        "brand-edge" => include_str!("../assets/tabler/brand-edge.svg"),
        "plug-connected" => include_str!("../assets/tabler/plug-connected.svg"),
        "shield-lock" => include_str!("../assets/tabler/shield-lock.svg"),
        "access-point" => include_str!("../assets/tabler/access-point.svg"),
        _ => include_str!("../assets/tabler/file.svg"),
    };

    let hex = color_to_hex(color);
    raw.replace("currentColor", &hex).into_bytes()
}

pub fn tabler_icon(ui: &mut egui::Ui, name: &str, size: f32, color: Color32) -> egui::Response {
    let hex = color_to_hex(color);
    let uri = format!("bytes://tabler/{}-{}.svg", name, hex);
    let bytes = tabler_svg_bytes(name, color);
    ui.add(
        egui::Image::from_bytes(uri, bytes)
            .fit_to_exact_size(egui::Vec2::splat(size)),
    )
}
