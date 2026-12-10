#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod dlna;
mod icon;
mod server;
mod tabler;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod tray;
mod tunnel;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Frame, Margin, RichText,
    Stroke, Vec2,
};
use serde::{Deserialize, Serialize};
use server::{
    list_network_interfaces, render_qr_svg, resolve_advertised_ip, run_http_server, AccessMode,
    BrowserKind, OsKind, ServerConfig, SharedServerState, VirtualMount,
};
use tabler::tabler_icon;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tunnel::{find_binary_in_path, run_public_tunnel, TunnelProvider};

const UNCUT_TTF: &[u8] = include_bytes!("../assets/fonts/UncutSans-Variable.ttf");

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedAppConfig {
    shared_dir: PathBuf,
    /// Additional virtual folder mounts. `shared_dir` stays the primary mount
    /// so configs written by older builds keep loading.
    #[serde(default)]
    mounts: Vec<PathBuf>,
    port: u16,
    #[serde(default)]
    bind_ip: Option<String>,
    theme_mode: String,
    language: String,
    #[serde(default = "default_access_mode")]
    access_mode: String,
    allow_delete: bool,
    speed_limit_kbps: u64,
    #[serde(default)]
    dlna_enabled: bool,
    #[serde(default = "default_dlna_port")]
    dlna_port: u16,
    #[serde(default)]
    tunnel_enabled: bool,
    #[serde(default = "default_tunnel_provider")]
    tunnel_provider: String,
    #[serde(default)]
    ngrok_authtoken: String,
    #[serde(default = "default_sound_enabled")]
    sound_enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeroUrlMode {
    LanIp,
    Mdns,
    PublicTunnel,
}

fn default_access_mode() -> String {
    "read_write".to_string()
}

fn default_tunnel_provider() -> String {
    "cloudflared".to_string()
}

fn default_sound_enabled() -> bool {
    true
}

fn default_dlna_port() -> u16 {
    8200
}

fn resolve_config_file_path(portable_flag: bool) -> Option<PathBuf> {
    let exe_adjacent = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("xshared.json")));

    if portable_flag {
        return exe_adjacent.or_else(|| Some(PathBuf::from("xshared.json")));
    }

    if let Some(ref adj) = exe_adjacent {
        if adj.exists() {
            return Some(adj.clone());
        }
    }

    dirs::config_dir()
        .map(|d| d.join("xshared").join("config.json"))
        .or(exe_adjacent)
}

fn load_persisted_config(path: &PathBuf) -> Option<PersistedAppConfig> {
    let content = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<PersistedAppConfig>(&content).ok()
}

fn save_persisted_config(path: &PathBuf, cfg: &PersistedAppConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

/// Mount paths from a saved config, ignoring folders that no longer exist.
/// Falls back to the legacy single `shared_dir` field when `mounts` is empty.
///
/// shortcut: a mount whose drive is unplugged at launch is dropped from the
/// live config (and from the next save). Remember missing paths here when
/// removable-drive mounts need to survive a reboot without the drive attached.
fn persisted_mount_paths(cfg: &PersistedAppConfig) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = cfg
        .mounts
        .iter()
        .filter(|path| path.is_dir())
        .cloned()
        .collect();
    if paths.is_empty() && cfg.shared_dir.is_dir() {
        paths.push(cfg.shared_dir.clone());
    }
    paths
}

#[derive(Clone, Copy, Debug)]
struct SecondOrderSpringState {
    pos: f32,
    vel: f32,
    last_time: f64,
}

/// Evaluates a second-order spring-damper differential equation (`x'' + 2 * zeta * omega * x' + omega^2 * (x - target) = 0`)
/// and requests continuous `egui` repaints until both position and velocity settle to equilibrium.
fn animate_spring_f32(
    ctx: &egui::Context,
    id: egui::Id,
    target: f32,
    omega: f32,
    zeta: f32,
    initial_pos: Option<f32>,
) -> f32 {
    let now = ctx.input(|i| i.time);
    let state_id = id.with("spring_2nd_order");
    let prev = ctx.data(|d| d.get_temp::<SecondOrderSpringState>(state_id));

    let mut state = match prev {
        Some(s) => s,
        None => {
            let start = initial_pos.unwrap_or(target);
            let s = SecondOrderSpringState {
                pos: start,
                vel: 0.0,
                last_time: now,
            };
            ctx.data_mut(|d| d.insert_temp(state_id, s));
            if (start - target).abs() > 0.0005 {
                ctx.request_repaint();
            }
            return start;
        }
    };

    let raw_dt = (now - state.last_time) as f32;
    state.last_time = now;

    if raw_dt > 0.0 {
        // Clamp delta time to avoid jump spikes after window suspension, and substep for numerical stability.
        let dt = raw_dt.min(0.05);
        let steps = 4;
        let sub_dt = dt / (steps as f32);
        for _ in 0..steps {
            let disp = state.pos - target;
            let accel = -omega * omega * disp - 2.0 * zeta * omega * state.vel;
            state.vel += accel * sub_dt;
            state.pos += state.vel * sub_dt;
        }
    }

    if (state.pos - target).abs() < 0.0008 && state.vel.abs() < 0.005 {
        state.pos = target;
        state.vel = 0.0;
    } else {
        ctx.request_repaint();
    }

    ctx.data_mut(|d| d.insert_temp(state_id, state));
    state.pos
}

fn reset_spring_f32(ctx: &egui::Context, id: egui::Id, pos: f32) {
    let now = ctx.input(|i| i.time);
    let state_id = id.with("spring_2nd_order");
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id,
            SecondOrderSpringState {
                pos,
                vel: 0.0,
                last_time: now,
            },
        );
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppLang {
    En,
    Id,
}

impl AppLang {
    fn label(&self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Id => "Indonesia",
        }
    }

    fn as_code(&self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Id => "id",
        }
    }

    fn from_code(s: &str) -> Self {
        if s.trim().eq_ignore_ascii_case("id") || s.trim().eq_ignore_ascii_case("indonesia") {
            Self::Id
        } else {
            Self::En
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorMode {
    System,
    Dark,
    Light,
}

impl ColorMode {
    fn label(&self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    fn as_code(&self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    fn from_code(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => Self::System,
        }
    }

    fn icon_name(&self) -> &'static str {
        match self {
            Self::System => "device-desktop",
            Self::Dark => "moon",
            Self::Light => "sun",
        }
    }

    fn resolve_is_dark(&self, ctx: &egui::Context) -> bool {
        match self {
            Self::Dark => true,
            Self::Light => false,
            Self::System => match ctx.system_theme() {
                Some(egui::Theme::Light) => false,
                Some(egui::Theme::Dark) | None => true,
            },
        }
    }
}

struct CukupBoardPalette {
    is_dark: bool,
    ground: Color32,
    tile: Color32,
    tile_alt: Color32,
    tile_active: Color32,
    ink: Color32,
    ink_soft: Color32,
    ink_muted: Color32,
    accent: Color32,
    accent_ink: Color32,
    success: Color32,
    status_ok: Color32,
    status_err: Color32,
}

impl CukupBoardPalette {
    // Dark uses Cukup Kopi tone steps; Light uses Cukup Terang tone steps.
    #[allow(dead_code)]
    fn from_is_dark(is_dark: bool) -> Self {
        Self::from_is_dark_with_vibrancy(is_dark, false)
    }

    fn from_is_dark_with_vibrancy(is_dark: bool, vibrancy: bool) -> Self {
        if is_dark {
            let ground = if vibrancy {
                Color32::from_rgba_unmultiplied(0x16, 0x14, 0x13, 148)
            } else {
                Color32::from_rgb(0x16, 0x14, 0x13)
            };
            let tile = if vibrancy {
                Color32::from_rgba_unmultiplied(0x1F, 0x1C, 0x1A, 199)
            } else {
                Color32::from_rgb(0x1F, 0x1C, 0x1A)
            };
            let tile_alt = if vibrancy {
                Color32::from_rgba_unmultiplied(0x28, 0x24, 0x21, 219)
            } else {
                Color32::from_rgb(0x28, 0x24, 0x21)
            };
            let tile_active = if vibrancy {
                Color32::from_rgba_unmultiplied(0x34, 0x2E, 0x2A, 240)
            } else {
                Color32::from_rgb(0x34, 0x2E, 0x2A)
            };
            Self {
                is_dark: true,
                ground,
                tile,
                tile_alt,
                tile_active,
                ink: Color32::from_rgb(0xEC, 0xE5, 0xDD),
                ink_soft: Color32::from_rgb(0xC9, 0xBF, 0xB5),
                ink_muted: Color32::from_rgb(0x9E, 0x94, 0x89),
                accent: Color32::from_rgb(0xE8, 0x7D, 0x4B),
                accent_ink: Color32::from_rgb(0x16, 0x14, 0x13),
                success: Color32::from_rgb(0x4E, 0x9F, 0x6E),
                status_ok: Color32::from_rgb(0x7D, 0xAE, 0x72),
                status_err: Color32::from_rgb(0xE0, 0x77, 0x70),
            }
        } else {
            let ground = if vibrancy {
                Color32::from_rgba_unmultiplied(0xFA, 0xF8, 0xF5, 163)
            } else {
                Color32::from_rgb(0xFA, 0xF8, 0xF5)
            };
            let tile = if vibrancy {
                Color32::from_rgba_unmultiplied(0xEF, 0xEC, 0xE6, 204)
            } else {
                Color32::from_rgb(0xEF, 0xEC, 0xE6)
            };
            let tile_alt = if vibrancy {
                Color32::from_rgba_unmultiplied(0xE5, 0xE0, 0xD6, 224)
            } else {
                Color32::from_rgb(0xE5, 0xE0, 0xD6)
            };
            let tile_active = if vibrancy {
                Color32::from_rgba_unmultiplied(0xDA, 0xD3, 0xC6, 242)
            } else {
                Color32::from_rgb(0xDA, 0xD3, 0xC6)
            };
            Self {
                is_dark: false,
                ground,
                tile,
                tile_alt,
                tile_active,
                ink: Color32::from_rgb(0x22, 0x1E, 0x1B),
                ink_soft: Color32::from_rgb(0x4F, 0x48, 0x40),
                ink_muted: Color32::from_rgb(0x66, 0x5E, 0x55),
                accent: Color32::from_rgb(0xB0, 0x4F, 0x12),
                accent_ink: Color32::from_rgb(0xFA, 0xF8, 0xF5),
                success: Color32::from_rgb(0x2F, 0x7D, 0x4E),
                status_ok: Color32::from_rgb(0x1F, 0x61, 0x2E),
                status_err: Color32::from_rgb(0x9E, 0x2A, 0x31),
            }
        }
    }
}

fn apply_native_window_vibrancy(cc: &eframe::CreationContext<'_>) -> bool {
    #[cfg(target_os = "macos")]
    {
        if window_vibrancy::apply_vibrancy(
            cc,
            window_vibrancy::NSVisualEffectMaterial::HudWindow,
            Some(window_vibrancy::NSVisualEffectState::Active),
            Some(16.0),
        )
        .is_ok()
        {
            use objc2_app_kit::{NSView, NSWindowOrderingMode};
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = cc.window_handle() {
                if let RawWindowHandle::AppKit(appkit) = handle.as_raw() {
                    // window-vibrancy adds NSVisualEffectView as a subview of WinitView, which covers
                    // WinitView's OpenGL surface in AppKit. Move it to WinitView's superview below WinitView.
                    unsafe {
                        let view: &NSView = appkit.ns_view.cast().as_ref();
                        if let (Some(blurred_view), Some(superview)) =
                            (view.viewWithTag(91376254), view.superview())
                        {
                            blurred_view.removeFromSuperview();
                            blurred_view.setFrame(view.frame());
                            superview.addSubview_positioned_relativeTo(
                                &blurred_view,
                                NSWindowOrderingMode::Below,
                                Some(view),
                            );
                        }
                    }
                }
            }
            return true;
        }
    }
    #[cfg(target_os = "windows")]
    {
        if window_vibrancy::apply_acrylic(cc, Some((22, 20, 19, 160))).is_ok() {
            return true;
        }
        if window_vibrancy::apply_mica(cc, Some(true)).is_ok() {
            return true;
        }
    }
    let _ = cc;
    false
}

fn apply_native_vibrancy_to_viewport_title(title: &str, is_dark: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{
            NSAppearance, NSAppearanceCustomization, NSApplication, NSAutoresizingMaskOptions,
            NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
            NSVisualEffectView, NSWindowOrderingMode,
        };
        use objc2_foundation::{ns_string, MainThreadMarker};
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            let windows = app.windows();
            for window in windows.iter() {
                if window.title().to_string() == title {
                    let name = if is_dark {
                        ns_string!("NSAppearanceNameVibrantDark")
                    } else {
                        ns_string!("NSAppearanceNameAqua")
                    };
                    if let Some(appearance) = NSAppearance::appearanceNamed(name) {
                        window.setAppearance(Some(&appearance));
                    }
                    if let Some(content_view) = window.contentView() {
                        if let Some(superview) = unsafe { content_view.superview() } {
                            let already_has_vibrancy = superview.viewWithTag(91376254).is_some()
                                || content_view.viewWithTag(91376254).is_some()
                                || superview
                                    .subviews()
                                    .iter()
                                    .any(|v| v.downcast_ref::<NSVisualEffectView>().is_some());
                            if already_has_vibrancy {
                                return true;
                            }
                            let effect_view = NSVisualEffectView::initWithFrame(
                                mtm.alloc::<NSVisualEffectView>(),
                                content_view.frame(),
                            );
                            effect_view.setMaterial(NSVisualEffectMaterial::HUDWindow);
                            effect_view.setState(NSVisualEffectState::Active);
                            effect_view
                                .setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
                            effect_view.setAutoresizingMask(
                                NSAutoresizingMaskOptions::ViewWidthSizable
                                    | NSAutoresizingMaskOptions::ViewHeightSizable,
                            );
                            effect_view.setWantsLayer(true);
                            if let Some(layer) = effect_view.layer() {
                                layer.setCornerRadius(16.0);
                                layer.setMasksToBounds(true);
                            }
                            superview.addSubview_positioned_relativeTo(
                                &effect_view,
                                NSWindowOrderingMode::Below,
                                Some(&content_view),
                            );
                            return true;
                        }
                    }
                }
            }
        }
    }
    let _ = title;
    false
}

fn sync_macos_window_appearance(is_dark: bool) {
    #[cfg(target_os = "macos")]
    {
        use std::sync::atomic::{AtomicI8, Ordering};
        static LAST_THEME: AtomicI8 = AtomicI8::new(-1);
        let next = if is_dark { 1 } else { 0 };
        if LAST_THEME.swap(next, Ordering::Relaxed) == next {
            return;
        }
        use objc2_app_kit::{NSAppearance, NSAppearanceCustomization, NSApplication};
        use objc2_foundation::{ns_string, MainThreadMarker};
        if let Some(mtm) = MainThreadMarker::new() {
            let name = if is_dark {
                ns_string!("NSAppearanceNameVibrantDark")
            } else {
                ns_string!("NSAppearanceNameAqua")
            };
            if let Some(appearance) = NSAppearance::appearanceNamed(name) {
                let app = NSApplication::sharedApplication(mtm);
                for window in app.windows().iter() {
                    window.setAppearance(Some(&appearance));
                }
            }
        }
    }
    let _ = is_dark;
}

fn apply_board_visuals(ctx: &egui::Context, p: &CukupBoardPalette) {
    let mut visuals = if p.is_dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.panel_fill = p.ground;
    visuals.window_fill = p.tile;
    visuals.window_corner_radius = CornerRadius::same(18);
    visuals.window_stroke = Stroke::NONE;
    visuals.menu_corner_radius = CornerRadius::same(14);
    visuals.extreme_bg_color = p.tile_alt;
    visuals.faint_bg_color = p.tile;
    visuals.override_text_color = Some(p.ink);

    visuals.widgets.noninteractive.bg_fill = p.tile;
    visuals.widgets.noninteractive.weak_bg_fill = p.tile;
    visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.5, p.ink);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(5);

    visuals.widgets.inactive.bg_fill = p.tile_alt;
    visuals.widgets.inactive.weak_bg_fill = p.tile_alt;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.5, p.ink);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(5);

    visuals.widgets.hovered.bg_fill = p.tile_active;
    visuals.widgets.hovered.weak_bg_fill = p.tile_active;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.5, p.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, p.ink);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(5);

    visuals.widgets.active.bg_fill = p.accent;
    visuals.widgets.active.weak_bg_fill = p.accent;
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals.widgets.active.fg_stroke = Stroke::new(1.5, p.accent_ink);
    visuals.widgets.active.corner_radius = CornerRadius::same(5);

    visuals.selection.bg_fill = p.accent;
    visuals.selection.stroke = Stroke::new(1.5, p.accent_ink);

    let mut style = (*ctx.style()).clone();
    style.interaction.selectable_labels = false;
    style.animation_time = 0.22;
    style.visuals = visuals;
    ctx.set_style(style);
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color32::from_rgba_unmultiplied(
        (a.r() as f32 * inv + b.r() as f32 * t).round() as u8,
        (a.g() as f32 * inv + b.g() as f32 * t).round() as u8,
        (a.b() as f32 * inv + b.b() as f32 * t).round() as u8,
        (a.a() as f32 * inv + b.a() as f32 * t).round() as u8,
    )
}

fn box_blur_rgba(img: &egui::ColorImage, radius: usize, passes: usize) -> egui::ColorImage {
    let [w, h] = img.size;
    if w == 0 || h == 0 || radius == 0 {
        return img.clone();
    }
    // Downscale by 2x before multi-pass box blur for smooth, wide Gaussian-like blur at instant speed
    let dw = (w / 2).max(1);
    let dh = (h / 2).max(1);
    let mut src = vec![[0u32; 4]; dw * dh];
    for y in 0..dh {
        for x in 0..dw {
            let p = img.pixels[(y * 2).min(h - 1) * w + (x * 2).min(w - 1)];
            src[y * dw + x] = [p.r() as u32, p.g() as u32, p.b() as u32, 255];
        }
    }
    let mut dst = vec![[0u32; 4]; dw * dh];
    let r = radius as isize;

    for _ in 0..passes {
        // Horizontal blur pass
        for y in 0..dh {
            for x in 0..dw {
                let mut acc = [0u32; 3];
                let mut count = 0u32;
                for dx in -r..=r {
                    let nx = (x as isize + dx).clamp(0, dw as isize - 1) as usize;
                    let px = src[y * dw + nx];
                    acc[0] += px[0];
                    acc[1] += px[1];
                    acc[2] += px[2];
                    count += 1;
                }
                dst[y * dw + x] = [acc[0] / count, acc[1] / count, acc[2] / count, 255];
            }
        }
        // Vertical blur pass
        for y in 0..dh {
            for x in 0..dw {
                let mut acc = [0u32; 3];
                let mut count = 0u32;
                for dy in -r..=r {
                    let ny = (y as isize + dy).clamp(0, dh as isize - 1) as usize;
                    let px = dst[ny * dw + x];
                    acc[0] += px[0];
                    acc[1] += px[1];
                    acc[2] += px[2];
                    count += 1;
                }
                src[y * dw + x] = [acc[0] / count, acc[1] / count, acc[2] / count, 255];
            }
        }
    }

    let pixels = src
        .into_iter()
        .map(|px| Color32::from_rgb(px[0] as u8, px[1] as u8, px[2] as u8))
        .collect();
    egui::ColorImage {
        size: [dw, dh],
        pixels,
    }
}

fn open_external_url(url: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

fn setup_uncut_sans(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "UncutSans".to_owned(),
        Arc::new(FontData::from_static(UNCUT_TTF)),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "UncutSans".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "UncutSans".to_owned());
    ctx.set_fonts(fonts);
}

fn tile_frame(fill: Color32, padding_x: i8, padding_y: i8) -> Frame {
    Frame::NONE
        .fill(fill)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(padding_x, padding_y))
}

fn dialog_frame(fill: Color32, padding_x: i8, padding_y: i8) -> Frame {
    Frame::NONE
        .fill(fill)
        .corner_radius(CornerRadius::same(18))
        .inner_margin(Margin::symmetric(padding_x, padding_y))
}

fn format_transfer_rate(kbps: f64) -> String {
    let v = if kbps.is_finite() && kbps > 0.0 { kbps } else { 0.0 };
    if v >= 1024.0 * 1024.0 {
        format!("{:.2} GB/s", v / (1024.0 * 1024.0))
    } else if v >= 1024.0 {
        format!("{:.2} MB/s", v / 1024.0)
    } else {
        format!("{:.1} KB/s", v)
    }
}

fn format_total_bytes(bytes: u64) -> String {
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

fn throughput_peak_kbps(history: &VecDeque<(f64, f64)>) -> f64 {
    let mut peak = 0.0_f64;
    for &(up, down) in history.iter() {
        if up.is_finite() && up > peak {
            peak = up;
        }
        if down.is_finite() && down > peak {
            peak = down;
        }
    }
    peak
}

fn paint_dual_throughput_chart(
    painter: &egui::Painter,
    rect: egui::Rect,
    history: &VecDeque<(f64, f64)>,
    up_color: Color32,
    down_color: Color32,
    stroke_width: f32,
    fill_alpha: u8,
) {
    if rect.width() <= 2.0 || rect.height() <= 2.0 || history.is_empty() {
        return;
    }

    let scale_max = throughput_peak_kbps(history).max(1.0);
    let count = history.len();
    let denom = (count.saturating_sub(1)).max(1) as f32;
    let left = rect.left();
    let right = rect.right();
    let top = rect.top() + 1.5;
    let bottom = rect.bottom() - 1.5;
    let usable_w = (right - left).max(1.0);
    let usable_h = (bottom - top).max(1.0);

    let mut up_points = Vec::with_capacity(count);
    let mut down_points = Vec::with_capacity(count);

    for (idx, &(up, down)) in history.iter().enumerate() {
        let x = if count <= 1 {
            right
        } else {
            left + (idx as f32 / denom) * usable_w
        };
        let up_norm = (up.max(0.0) / scale_max).clamp(0.0, 1.0) as f32;
        let down_norm = (down.max(0.0) / scale_max).clamp(0.0, 1.0) as f32;
        up_points.push(egui::pos2(x, bottom - up_norm * usable_h));
        down_points.push(egui::pos2(x, bottom - down_norm * usable_h));
    }

    let draw_area_fill = |points: &[egui::Pos2], color: Color32| {
        if points.len() < 2 || fill_alpha == 0 {
            return;
        }
        let fill_c =
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), fill_alpha);
        for pair in points.windows(2) {
            let p0 = pair[0];
            let p1 = pair[1];
            let b0 = egui::pos2(p0.x, bottom);
            let b1 = egui::pos2(p1.x, bottom);
            painter.add(egui::Shape::convex_polygon(
                vec![b0, p0, p1, b1],
                fill_c,
                Stroke::NONE,
            ));
        }
    };

    draw_area_fill(&down_points, down_color);
    draw_area_fill(&up_points, up_color);

    if down_points.len() >= 2 {
        painter.add(egui::epaint::PathShape::line(
            down_points,
            Stroke::new(stroke_width, down_color),
        ));
    }
    if up_points.len() >= 2 {
        painter.add(egui::epaint::PathShape::line(
            up_points,
            Stroke::new(stroke_width, up_color),
        ));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpeedUnit {
    Kbps,
    Mbps,
}

impl SpeedUnit {
    fn label(&self) -> &'static str {
        match self {
            Self::Kbps => "KB/s",
            Self::Mbps => "MB/s",
        }
    }
}

fn format_speed_limit_badge(kbps: u64) -> String {
    if kbps >= 1024 && kbps % 1024 == 0 {
        format!("{} MB/s", kbps / 1024)
    } else if kbps >= 1024 {
        format!("{:.1} MB/s", kbps as f64 / 1024.0)
    } else {
        format!("{} KB/s", kbps)
    }
}

fn format_uptime(dur: Duration) -> String {
    let total_secs = dur.as_secs();
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    format!("{:02}:{:02}:{:02}", hours, mins, secs)
}

fn format_bytes_compact(bytes: u64) -> String {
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

fn os_icon_name(kind: OsKind) -> &'static str {
    match kind {
        OsKind::Macos => "brand-apple",
        OsKind::Ios | OsKind::Ipados => "brand-apple",
        OsKind::Windows => "brand-windows",
        OsKind::Android => "brand-android",
        OsKind::Linux => "brand-ubuntu",
        OsKind::Unknown => "device-desktop",
    }
}

fn browser_icon_name(kind: BrowserKind) -> &'static str {
    match kind {
        BrowserKind::Safari => "brand-safari",
        BrowserKind::Chrome => "brand-chrome",
        BrowserKind::Firefox => "brand-firefox",
        BrowserKind::Edge => "brand-edge",
        BrowserKind::Cli => "terminal",
        BrowserKind::Opera | BrowserKind::Browser => "world",
    }
}

fn interface_icon_name(kind: &str) -> &'static str {
    match kind {
        "wifi" => "wifi",
        "ethernet" => "plug-connected",
        "vpn" => "shield-lock",
        "hotspot" => "access-point",
        _ => "server",
    }
}

#[derive(Clone, PartialEq)]
struct PendingConfigDraft {
    mode: ColorMode,
    lang: AppLang,
    mount_paths: Vec<String>,
    port_input: String,
    password_enabled: bool,
    password_input: String,
    show_password: bool,
    allow_delete: bool,
    access_mode: AccessMode,
    speed_limit_enabled: bool,
    speed_limit_input: String,
    speed_limit_unit: SpeedUnit,
    dlna_enabled: bool,
    dlna_port_input: String,
    bind_ip: Option<String>,
    tunnel_provider: TunnelProvider,
    tunnel_enabled: bool,
    ngrok_authtoken: String,
    sound_enabled: bool,
}

struct XSharedDesktopApp {
    rt: Arc<Runtime>,
    state: Arc<SharedServerState>,
    config_path: Option<PathBuf>,
    app_icon_tex: egui::TextureHandle,
    blur_tex: Option<egui::TextureHandle>,
    vibrancy_active: bool,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    tray: Option<tray::Tray>,
    was_modal_open: bool,
    was_logs_open: bool,
    lang: AppLang,
    mode: ColorMode,
    show_config_modal: bool,
    config_draft: Option<PendingConfigDraft>,
    show_about_modal: bool,
    show_quit_modal: bool,
    show_clipboard_modal: bool,
    show_clients_modal: bool,
    clipboard_input: String,
    clipboard_copied_until: Option<Instant>,
    allow_immediate_quit: bool,
    show_logs_window: bool,
    mount_paths: Vec<String>,
    port_input: String,
    password_enabled: bool,
    password_input: String,
    show_password: bool,
    access_mode: AccessMode,
    allow_delete: bool,
    speed_limit_enabled: bool,
    speed_limit_input: String,
    speed_limit_unit: SpeedUnit,
    dlna_enabled: bool,
    dlna_port_input: String,
    dlna_shutdown_tx: Option<oneshot::Sender<()>>,
    dlna_ssdp: Option<dlna::SsdpHandle>,
    selected_bind_ip: Option<String>,
    lan_ip: String,
    active_port: Option<u16>,
    has_ever_started: bool,
    started_at: Option<Instant>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    tunnel_stop_tx: Option<oneshot::Sender<()>>,
    tunnel_enabled: bool,
    tunnel_provider: TunnelProvider,
    ngrok_authtoken_input: String,
    sound_enabled: bool,
    hero_url_mode: HeroUrlMode,
    prev_hero_url_mode: HeroUrlMode,
    status_error: Option<String>,
    copied_until: Option<Instant>,
    throughput_history: VecDeque<(f64, f64)>,
    last_history_sample_at: Instant,
    show_traffic_popover: bool,
    was_traffic_popover_open: bool,
}

type XSharedApp = XSharedDesktopApp;

impl XSharedDesktopApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        rt: Arc<Runtime>,
        initial_state: Arc<SharedServerState>,
        cli_overrides: CliOverrides,
    ) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        setup_uncut_sans(&cc.egui_ctx);
        // Warm up the audio stream off the UI thread so the first click cue is
        // ready without stalling the frame.
        audio::prewarm();
        cc.egui_ctx.options_mut(|opt| {
            opt.zoom_with_keyboard = false;
        });
        cc.egui_ctx.set_zoom_factor(1.0);

        let config_path = resolve_config_file_path(cli_overrides.portable_config);
        let persisted = config_path.as_ref().and_then(load_persisted_config);

        let mut mode = ColorMode::System;
        let mut lang = AppLang::En;
        let mut tunnel_enabled = cli_overrides.tunnel_provider.is_some();
        let mut tunnel_provider = cli_overrides
            .tunnel_provider
            .unwrap_or(TunnelProvider::Cloudflared);
        let mut ngrok_authtoken_input = String::new();
        let mut sound_enabled = default_sound_enabled();

        if let Some(ref p_cfg) = persisted {
            mode = ColorMode::from_code(&p_cfg.theme_mode);
            lang = AppLang::from_code(&p_cfg.language);
            sound_enabled = p_cfg.sound_enabled;
            if cli_overrides.tunnel_provider.is_none() {
                tunnel_enabled = p_cfg.tunnel_enabled;
                tunnel_provider = TunnelProvider::from_code(&p_cfg.tunnel_provider);
            }
            ngrok_authtoken_input = p_cfg.ngrok_authtoken.clone();
            if let Ok(mut cfg) = initial_state.config.write() {
                if cli_overrides.shared_dir.is_none() {
                    let paths = persisted_mount_paths(p_cfg);
                    if !paths.is_empty() {
                        cfg.mounts = VirtualMount::from_paths(&paths);
                    }
                }
                if cli_overrides.port.is_none() && (1024..=65535).contains(&p_cfg.port) {
                    cfg.port = find_available_port(p_cfg.port);
                }
                if cli_overrides.access_mode.is_none() {
                    cfg.access_mode = AccessMode::from_code(&p_cfg.access_mode);
                }
                if !cli_overrides.allow_delete {
                    cfg.allow_delete = p_cfg.allow_delete;
                }
                if cli_overrides.speed_limit_kbps.is_none() {
                    cfg.speed_limit_kbps = p_cfg.speed_limit_kbps;
                }
                if cli_overrides.bind_ip.is_none() {
                    cfg.bind_ip = p_cfg.bind_ip.clone();
                }
                if cli_overrides.dlna_enabled.is_none() {
                    cfg.dlna_enabled = p_cfg.dlna_enabled;
                }
                if cli_overrides.dlna_port.is_none() && (1024..=65535).contains(&p_cfg.dlna_port)
                {
                    cfg.dlna_port = p_cfg.dlna_port;
                }
            }
            if cli_overrides.speed_limit_kbps.is_none() {
                initial_state.set_speed_limit_kbps(p_cfg.speed_limit_kbps);
            }
        }

        let vibrancy_active = apply_native_window_vibrancy(cc);
        let is_dark = mode.resolve_is_dark(&cc.egui_ctx);
        let palette = CukupBoardPalette::from_is_dark_with_vibrancy(is_dark, vibrancy_active);
        apply_board_visuals(&cc.egui_ctx, &palette);

        let (
            mount_paths,
            port,
            bind_ip,
            password,
            access_mode,
            allow_delete,
            speed_limit_kbps,
            dlna_enabled,
            dlna_port,
        ) = {
            let cfg = initial_state.config.read().unwrap();
            (
                cfg.mounts
                    .iter()
                    .map(|m| m.path.display().to_string())
                    .collect::<Vec<String>>(),
                cfg.port,
                cfg.bind_ip.clone(),
                cfg.password.clone().unwrap_or_default(),
                cfg.access_mode,
                cfg.allow_delete,
                cfg.speed_limit_kbps,
                cfg.dlna_enabled,
                cfg.dlna_port,
            )
        };

        let (speed_limit_enabled, speed_limit_input, speed_limit_unit) = if speed_limit_kbps == 0 {
            (false, "200".to_string(), SpeedUnit::Kbps)
        } else if speed_limit_kbps >= 1024 && speed_limit_kbps % 1024 == 0 {
            (
                true,
                (speed_limit_kbps / 1024).to_string(),
                SpeedUnit::Mbps,
            )
        } else {
            (true, speed_limit_kbps.to_string(), SpeedUnit::Kbps)
        };

        let icon_rgba = icon::render_mac_app_icon_rgba(128);
        let color_image = egui::ColorImage::from_rgba_unmultiplied([128, 128], &icon_rgba);
        let app_icon_tex = cc.egui_ctx.load_texture(
            "xshared_original_app_icon",
            color_image,
            egui::TextureOptions::LINEAR,
        );

        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let tray = {
            let installed = tray::Tray::install(icon_rgba.clone(), 128);
            if installed.is_none() {
                initial_state.push_log("TRAY", "System tray icon unavailable");
            }
            installed
        };

        let app = Self {
            rt,
            state: initial_state,
            config_path,
            app_icon_tex,
            blur_tex: None,
            vibrancy_active,
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            tray,
            was_modal_open: false,
            was_logs_open: false,
            lang,
            mode,
            show_config_modal: false,
            config_draft: None,
            show_about_modal: false,
            show_quit_modal: false,
            show_clipboard_modal: false,
            show_clients_modal: false,
            clipboard_input: String::new(),
            clipboard_copied_until: None,
            allow_immediate_quit: false,
            show_logs_window: false,
            mount_paths,
            port_input: port.to_string(),
            password_enabled: !password.is_empty(),
            password_input: password,
            show_password: false,
            access_mode,
            allow_delete,
            speed_limit_enabled,
            speed_limit_input,
            speed_limit_unit,
            dlna_enabled,
            dlna_port_input: dlna_port.to_string(),
            dlna_shutdown_tx: None,
            dlna_ssdp: None,
            selected_bind_ip: bind_ip.clone(),
            lan_ip: resolve_advertised_ip(bind_ip.as_deref()),
            active_port: None,
            has_ever_started: false,
            started_at: None,
            shutdown_tx: None,
            tunnel_stop_tx: None,
            tunnel_enabled,
            tunnel_provider,
            ngrok_authtoken_input,
            sound_enabled,
            hero_url_mode: HeroUrlMode::LanIp,
            prev_hero_url_mode: HeroUrlMode::LanIp,
            status_error: None,
            copied_until: None,
            throughput_history: VecDeque::from(vec![(0.0, 0.0); 60]),
            last_history_sample_at: Instant::now(),
            show_traffic_popover: false,
            was_traffic_popover_open: false,
        };
        app
    }

    fn tr<'a>(&self, en: &'a str, id: &'a str) -> &'a str {
        match self.lang {
            AppLang::En => en,
            AppLang::Id => id,
        }
    }

    fn primary_folder(&self) -> String {
        self.mount_paths
            .first()
            .cloned()
            .unwrap_or_else(|| String::from("."))
    }

    fn create_config_draft(&self) -> PendingConfigDraft {
        PendingConfigDraft {
            mode: self.mode,
            lang: self.lang,
            mount_paths: self.mount_paths.clone(),
            port_input: self.port_input.clone(),
            password_enabled: self.password_enabled,
            password_input: self.password_input.clone(),
            show_password: self.show_password,
            allow_delete: self.allow_delete,
            access_mode: self.access_mode,
            speed_limit_enabled: self.speed_limit_enabled,
            speed_limit_input: self.speed_limit_input.clone(),
            speed_limit_unit: self.speed_limit_unit,
            dlna_enabled: self.dlna_enabled,
            dlna_port_input: self.dlna_port_input.clone(),
            bind_ip: self.selected_bind_ip.clone(),
            tunnel_provider: self.tunnel_provider,
            tunnel_enabled: self.tunnel_enabled,
            ngrok_authtoken: self.ngrok_authtoken_input.clone(),
            sound_enabled: self.sound_enabled,
        }
    }

    fn apply_config_draft(&mut self, draft: PendingConfigDraft) {
        self.mode = draft.mode;
        self.lang = draft.lang;
        self.mount_paths = draft.mount_paths;
        self.port_input = draft.port_input;
        self.password_enabled = draft.password_enabled;
        self.password_input = draft.password_input;
        self.show_password = draft.show_password;
        self.allow_delete = draft.allow_delete;
        self.access_mode = draft.access_mode;
        self.speed_limit_enabled = draft.speed_limit_enabled;
        self.speed_limit_input = draft.speed_limit_input;
        self.speed_limit_unit = draft.speed_limit_unit;
        self.dlna_enabled = draft.dlna_enabled;
        self.dlna_port_input = draft.dlna_port_input;
        self.selected_bind_ip = draft.bind_ip;
        self.tunnel_provider = draft.tunnel_provider;
        self.tunnel_enabled = draft.tunnel_enabled;
        self.ngrok_authtoken_input = draft.ngrok_authtoken;
        self.sound_enabled = draft.sound_enabled;

        if self.active_port.is_some() {
            self.start_server();
        } else {
            let _ = self.sync_config_to_server();
            if !self.tunnel_enabled {
                self.stop_tunnel();
            }
        }
        self.persist_config();
    }

    fn current_speed_limit_kbps(&self) -> u64 {
        if self.speed_limit_enabled {
            let raw_val: f64 = self.speed_limit_input.trim().parse().unwrap_or(0.0);
            if raw_val > 0.0 {
                match self.speed_limit_unit {
                    SpeedUnit::Kbps => raw_val.round() as u64,
                    SpeedUnit::Mbps => (raw_val * 1024.0).round() as u64,
                }
            } else {
                0
            }
        } else {
            0
        }
    }

    fn persist_config(&self) {
        let Some(ref path) = self.config_path else {
            return;
        };
        let (mount_paths, port) = if let Ok(cfg) = self.state.config.read() {
            (
                cfg.mounts
                    .iter()
                    .map(|m| m.path.clone())
                    .collect::<Vec<PathBuf>>(),
                cfg.port,
            )
        } else {
            (
                self.mount_paths
                    .iter()
                    .map(|p| PathBuf::from(p.trim()))
                    .collect::<Vec<PathBuf>>(),
                self.port_input.trim().parse::<u16>().unwrap_or(8787),
            )
        };
        let shared_dir = mount_paths
            .first()
            .cloned()
            .unwrap_or_else(|| PathBuf::from("."));
        let persisted = PersistedAppConfig {
            shared_dir,
            mounts: mount_paths,
            port,
            bind_ip: self.selected_bind_ip.clone(),
            theme_mode: self.mode.as_code().to_string(),
            language: self.lang.as_code().to_string(),
            access_mode: self.access_mode.as_code().to_string(),
            allow_delete: self.allow_delete,
            speed_limit_kbps: self.current_speed_limit_kbps(),
            dlna_enabled: self.dlna_enabled,
            dlna_port: self
                .dlna_port_input
                .trim()
                .parse::<u16>()
                .unwrap_or_else(|_| default_dlna_port()),
            tunnel_enabled: self.tunnel_enabled,
            tunnel_provider: self.tunnel_provider.as_code().to_string(),
            ngrok_authtoken: self.ngrok_authtoken_input.trim().to_string(),
            sound_enabled: self.sound_enabled,
        };
        if let Err(e) = save_persisted_config(path, &persisted) {
            self.state
                .push_log("CONFIG", format!("Failed to save config: {}", e));
        }
    }

    fn start_dlna(&mut self) {
        self.stop_dlna();
        let (enabled, dlna_port) = match self.state.config.read() {
            Ok(cfg) => (cfg.dlna_enabled, cfg.dlna_port),
            Err(_) => return,
        };
        if !enabled {
            return;
        }
        let (tx, rx) = oneshot::channel();
        self.dlna_shutdown_tx = Some(tx);
        let state_clone = self.state.clone();
        self.rt.spawn(async move {
            if let Err(e) = dlna::run_http_server(state_clone.clone(), dlna_port, rx).await {
                state_clone.push_log("DLNA", e);
            }
        });
        self.dlna_ssdp = dlna::spawn_ssdp(self.state.clone());
    }

    fn stop_dlna(&mut self) {
        if let Some(tx) = self.dlna_shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.dlna_ssdp.take() {
            handle.stop();
        }
    }

    fn start_tunnel(&mut self, port: u16) {
        self.stop_tunnel();
        if !self.tunnel_enabled {
            return;
        }
        let (stop_tx, stop_rx) = oneshot::channel();
        self.tunnel_stop_tx = Some(stop_tx);
        let provider = self.tunnel_provider;
        let authtoken = if self.ngrok_authtoken_input.trim().is_empty() {
            None
        } else {
            Some(self.ngrok_authtoken_input.trim().to_string())
        };
        let state_clone = self.state.clone();
        self.rt.spawn(async move {
            run_public_tunnel(provider, port, authtoken, state_clone, stop_rx).await;
        });
    }

    fn stop_tunnel(&mut self) {
        if let Some(tx) = self.tunnel_stop_tx.take() {
            let _ = tx.send(());
        }
        self.state.set_tunnel_state(None, None);
        if self.hero_url_mode == HeroUrlMode::PublicTunnel {
            self.hero_url_mode = HeroUrlMode::LanIp;
        }
    }

    fn sync_config_to_server(&mut self) -> Result<u16, String> {
        let mut mount_paths: Vec<PathBuf> = Vec::new();
        for raw in &self.mount_paths {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let path = PathBuf::from(trimmed);
            if !path.exists() || !path.is_dir() {
                return Err(self
                    .tr(
                        "Every shared folder must exist and be a directory.",
                        "Setiap folder yang dibagikan harus ada dan berupa direktori.",
                    )
                    .to_string());
            }
            if !mount_paths.contains(&path) {
                mount_paths.push(path);
            }
        }
        if mount_paths.is_empty() {
            return Err(self
                .tr(
                    "Choose at least one shared folder.",
                    "Pilih minimal satu folder yang dibagikan.",
                )
                .to_string());
        }
        let port: u16 = self.port_input.trim().parse().map_err(|_| {
            self.tr(
                "Port must be a number between 1024 and 65535.",
                "Nomor port harus berupa angka antara 1024 hingga 65535.",
            )
            .to_string()
        })?;
        let dlna_port: u16 = self.dlna_port_input.trim().parse().map_err(|_| {
            self.tr(
                "DLNA port must be a number between 1024 and 65535.",
                "Port DLNA harus berupa angka antara 1024 hingga 65535.",
            )
            .to_string()
        })?;
        if self.dlna_enabled && dlna_port == port {
            return Err(self
                .tr(
                    "The DLNA port must differ from the HTTPS port.",
                    "Port DLNA harus berbeda dari port HTTPS.",
                )
                .to_string());
        }

        let pw = if self.password_enabled && !self.password_input.trim().is_empty() {
            Some(self.password_input.trim().to_string())
        } else {
            None
        };

        let limit_kbps = self.current_speed_limit_kbps();
        self.state.set_speed_limit_kbps(limit_kbps);
        self.lan_ip = resolve_advertised_ip(self.selected_bind_ip.as_deref());

        if let Ok(mut cfg) = self.state.config.write() {
            cfg.mounts = VirtualMount::from_paths(&mount_paths);
            cfg.port = port;
            cfg.bind_ip = self.selected_bind_ip.clone();
            cfg.password = pw;
            cfg.access_mode = self.access_mode;
            cfg.allow_delete = self.allow_delete;
            cfg.speed_limit_kbps = limit_kbps;
            cfg.dlna_enabled = self.dlna_enabled;
            cfg.dlna_port = dlna_port;
        }
        self.state.broadcast_fs_change("access_mode", "");
        if let Ok(mut sessions) = self.state.sessions.write() {
            sessions.clear();
        }
        Ok(port)
    }

    /// Plays a UI cue when sound is enabled. Safe to call from the UI thread:
    /// the cue is queued and mixed on the audio thread.
    fn play_sound(&self, cue: audio::Cue) {
        audio::play(cue, self.sound_enabled);
    }

    fn start_server(&mut self) {
        self.stop_server_silent();
        self.lan_ip = resolve_advertised_ip(self.selected_bind_ip.as_deref());

        let port = match self.sync_config_to_server() {
            Ok(p) => p,
            Err(msg) => {
                self.status_error = Some(msg);
                self.play_sound(audio::Cue::Error);
                return;
            }
        };

        let (tx, rx) = oneshot::channel();
        let state_clone = self.state.clone();
        self.rt.spawn(async move {
            if let Err(e) = run_http_server(state_clone.clone(), port, rx).await {
                state_clone.push_log("ERROR", e);
            }
        });

        self.shutdown_tx = Some(tx);
        self.active_port = Some(port);
        self.has_ever_started = true;
        self.started_at = Some(Instant::now());
        self.status_error = None;
        if self.tunnel_enabled {
            self.start_tunnel(port);
        }
        self.start_dlna();
        self.play_sound(audio::Cue::ServerStarted);
    }

    fn stop_server(&mut self) {
        let was_running = self.shutdown_tx.is_some();
        self.stop_server_silent();
        if was_running {
            self.play_sound(audio::Cue::ServerStopped);
        }
    }

    /// Stops the server without a cue, used when restarting or quitting.
    fn stop_server_silent(&mut self) {
        self.stop_dlna();
        self.stop_tunnel();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
            self.state.push_log("SERVER", "HTTP server stopped");
        }
        self.active_port = None;
        self.started_at = None;
        self.show_traffic_popover = false;
        self.show_clients_modal = false;
    }

    /// Close button and OS close request: keep serving from the tray when
    /// possible, otherwise warn before quitting.
    fn request_close(&mut self, ctx: &egui::Context) {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if self.active_port.is_some() && self.tray.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.show_quit_modal = false;
            self.state
                .push_log("TRAY", "Window hidden to tray; server keeps running");
            return;
        }
        if self.active_port.is_some() {
            self.show_quit_modal = true;
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    fn poll_tray(&mut self, ctx: &egui::Context) {
        let Some(tray) = self.tray.as_mut() else {
            return;
        };
        let running = self.active_port.is_some();
        let tunnel_url = self.state.get_tunnel_url();
        tray.sync(self.lang == AppLang::Id, running, tunnel_url.is_some());

        for action in tray.poll() {
            match action {
                tray::TrayAction::OpenWindow => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                tray::TrayAction::CopyLanUrl => {
                    if let Some(port) = self.active_port {
                        ctx.copy_text(format!("https://{}:{}", self.lan_ip, port));
                        self.play_sound(audio::Cue::CopyLink);
                    }
                }
                tray::TrayAction::CopyTunnelUrl => {
                    if let Some(url) = &tunnel_url {
                        ctx.copy_text(url.clone());
                        self.play_sound(audio::Cue::CopyLink);
                    }
                }
                tray::TrayAction::ToggleServer => {
                    if self.active_port.is_some() {
                        self.stop_server();
                    } else {
                        self.start_server();
                    }
                }
                tray::TrayAction::Quit => {
                    self.stop_server_silent();
                    self.allow_immediate_quit = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    break;
                }
            }
        }
    }
}

fn paint_capsule_button_chrome(
    ui: &egui::Ui,
    rect: egui::Rect,
    fill: Color32,
    hover_t: f32,
    hover_rgb: (u8, u8, u8),
) {
    let is_light_fill = (fill.r() as u16 + fill.g() as u16 + fill.b() as u16) > 540;
    let base_rim = if is_light_fill {
        Color32::from_rgba_unmultiplied(34, 30, 27, 16)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 14)
    };
    let hover_rim = Color32::from_rgba_unmultiplied(hover_rgb.0, hover_rgb.1, hover_rgb.2, 68);
    let rim_color = lerp_color(base_rim, hover_rim, hover_t);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(255),
        Stroke::new(0.65, rim_color),
        egui::StrokeKind::Inside,
    );
}

fn tile_button(
    ui: &mut egui::Ui,
    fill: Color32,
    padding_x: i8,
    padding_y: i8,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let hover_mem_id = ui.next_auto_id().with("btn_micro_hover");
    let prev_hovered = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(hover_mem_id))
        .unwrap_or(false);
    let hover_t = animate_spring_f32(
        ui.ctx(),
        hover_mem_id,
        if prev_hovered { 1.0 } else { 0.0 },
        32.0,
        0.82,
        Some(if prev_hovered { 1.0 } else { 0.0 }),
    )
    .clamp(0.0, 1.0);

    let bright_target = Color32::from_rgb(
        fill.r().saturating_add(20),
        fill.g().saturating_add(18),
        fill.b().saturating_add(16),
    );
    let animated_fill = lerp_color(fill, bright_target, hover_t);

    let inner = Frame::NONE
        .fill(animated_fill)
        .corner_radius(CornerRadius::same(255))
        .shadow(egui::Shadow {
            offset: [0, 3],
            blur: 10,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 56),
        })
        .inner_margin(Margin::symmetric(padding_x.max(12), padding_y))
        .show(ui, |ui| {
            ui.style_mut().interaction.selectable_labels = false;
            ui.horizontal(|ui| {
                add_contents(ui);
            });
        });
    let resp = ui.interact(inner.response.rect, inner.response.id, egui::Sense::click());
    ui.ctx()
        .data_mut(|d| d.insert_temp(hover_mem_id, resp.hovered()));

    paint_capsule_button_chrome(ui, inner.response.rect, fill, hover_t, (232, 125, 75));

    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn tile_button_with_shadow(
    ui: &mut egui::Ui,
    fill: Color32,
    padding_x: i8,
    padding_y: i8,
    shadow: egui::Shadow,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let hover_mem_id = ui.next_auto_id().with("btn_micro_hover");
    let prev_hovered = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(hover_mem_id))
        .unwrap_or(false);
    let hover_t = animate_spring_f32(
        ui.ctx(),
        hover_mem_id,
        if prev_hovered { 1.0 } else { 0.0 },
        32.0,
        0.82,
        Some(if prev_hovered { 1.0 } else { 0.0 }),
    )
    .clamp(0.0, 1.0);

    let bright_target = Color32::from_rgb(
        fill.r().saturating_add(20),
        fill.g().saturating_add(18),
        fill.b().saturating_add(16),
    );
    let animated_fill = lerp_color(fill, bright_target, hover_t);

    let inner = Frame::NONE
        .fill(animated_fill)
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(padding_x.max(12), padding_y))
        .shadow(shadow)
        .show(ui, |ui| {
            ui.style_mut().interaction.selectable_labels = false;
            ui.horizontal(|ui| {
                add_contents(ui);
            });
        });
    let resp = ui.interact(inner.response.rect, inner.response.id, egui::Sense::click());
    ui.ctx()
        .data_mut(|d| d.insert_temp(hover_mem_id, resp.hovered()));

    paint_capsule_button_chrome(ui, inner.response.rect, fill, hover_t, (255, 255, 255));

    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn board_text_input(
    ui: &mut egui::Ui,
    p: &CukupBoardPalette,
    text: &mut String,
    width: f32,
    password: bool,
    hint: &str,
) -> egui::Response {
    board_text_input_sized(ui, p, text, width, 5, 14.0, 12.5, password, hint)
}

fn board_text_input_sized(
    ui: &mut egui::Ui,
    p: &CukupBoardPalette,
    text: &mut String,
    width: f32,
    padding_y: i8,
    min_h: f32,
    font_size: f32,
    password: bool,
    hint: &str,
) -> egui::Response {
    let mut edit_resp: Option<egui::Response> = None;
    let inner = Frame::NONE
        .fill(p.tile_alt)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(9, padding_y))
        .show(ui, |ui| {
            ui.set_min_height(min_h);
            ui.horizontal(|ui| {
                let mut te = egui::TextEdit::singleline(text)
                    .frame(false)
                    .font(egui::FontId::proportional(font_size))
                    .text_color(p.ink)
                    .password(password)
                    .margin(Margin::ZERO)
                    .desired_width((width - 18.0).max(24.0));
                if !hint.is_empty() {
                    te = te.hint_text(RichText::new(hint).size(font_size - 0.5).color(p.ink_muted));
                }
                edit_resp = Some(ui.add(te));
            });
        });

    let frame_rect = inner.response.rect;
    let resp = edit_resp.unwrap_or(inner.response);
    let focused = resp.has_focus();
    let border_color = if focused {
        p.accent
    } else if resp.hovered() {
        p.ink_muted
    } else {
        p.tile_active
    };
    let border_width = if focused { 1.4 } else { 1.0 };
    ui.painter().rect_stroke(
        frame_rect,
        CornerRadius::same(8),
        Stroke::new(border_width, border_color),
        egui::StrokeKind::Inside,
    );
    resp
}

fn board_password_input(
    ui: &mut egui::Ui,
    p: &CukupBoardPalette,
    text: &mut String,
    show_password: &mut bool,
    width: f32,
    hint: &str,
) -> egui::Response {
    let mut edit_resp: Option<egui::Response> = None;
    let inner = Frame::NONE
        .fill(p.tile_alt)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(9, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let mut te = egui::TextEdit::singleline(text)
                    .frame(false)
                    .font(egui::FontId::proportional(12.5))
                    .text_color(p.ink)
                    .password(!*show_password)
                    .margin(Margin::ZERO)
                    .desired_width((width - 42.0).max(40.0));
                if !hint.is_empty() {
                    te = te.hint_text(RichText::new(hint).size(12.0).color(p.ink_muted));
                }
                edit_resp = Some(ui.add(te));

                let eye_icon = if *show_password { "eye-off" } else { "eye" };
                let eye_color = if *show_password { p.accent } else { p.ink_soft };
                let eye_resp = ui
                    .scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
                        tabler_icon(ui, eye_icon, 15.0, eye_color);
                    })
                    .response;
                if eye_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if eye_resp.clicked() {
                    *show_password = !*show_password;
                }
            });
        });

    let frame_rect = inner.response.rect;
    let resp = edit_resp.unwrap_or(inner.response);
    let focused = resp.has_focus();
    let border_color = if focused {
        p.accent
    } else if resp.hovered() {
        p.ink_muted
    } else {
        p.tile_active
    };
    let border_width = if focused { 1.4 } else { 1.0 };
    ui.painter().rect_stroke(
        frame_rect,
        CornerRadius::same(8),
        Stroke::new(border_width, border_color),
        egui::StrokeKind::Inside,
    );
    resp
}

fn board_checkbox(
    ui: &mut egui::Ui,
    p: &CukupBoardPalette,
    checked: &mut bool,
    label: &str,
) -> bool {
    let id = ui.make_persistent_id(label);
    let mut changed = false;

    let resp = ui
        .scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (box_rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                let anim_t = ui.ctx().animate_bool_responsive(id, *checked);
                let fill = lerp_color(p.tile_alt, p.accent, anim_t);
                let border_c = lerp_color(p.ink_muted, p.accent, anim_t);

                ui.painter()
                    .rect_filled(box_rect, CornerRadius::same(4), fill);
                ui.painter().rect_stroke(
                    box_rect,
                    CornerRadius::same(4),
                    Stroke::new(1.25, border_c),
                    egui::StrokeKind::Inside,
                );

                if *checked {
                    let hex = tabler::color_to_hex(p.accent_ink);
                    let uri = format!("bytes://tabler/check-{}.svg", hex);
                    let bytes = tabler::tabler_svg_bytes("check", p.accent_ink);
                    ui.put(
                        box_rect.shrink(2.0),
                        egui::Image::from_bytes(uri, bytes).fit_to_exact_size(Vec2::splat(12.0)),
                    );
                }

                ui.label(RichText::new(label).size(12.5).color(p.ink));
            });
        })
        .response;

    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        *checked = !*checked;
        changed = true;
    }
    changed
}

impl eframe::App for XSharedDesktopApp {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.vibrancy_active {
            egui::Rgba::TRANSPARENT.to_array()
        } else {
            visuals.panel_fill.to_normalized_gamma_f32()
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(500));
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        self.poll_tray(ctx);
        if (ctx.zoom_factor() - 1.0).abs() > f32::EPSILON {
            ctx.set_zoom_factor(1.0);
        }
        let is_dark = self.mode.resolve_is_dark(ctx);
        sync_macos_window_appearance(is_dark);
        let p = CukupBoardPalette::from_is_dark_with_vibrancy(is_dark, self.vibrancy_active);
        apply_board_visuals(ctx, &p);

        // Intercept OS / window close request while server is running
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.active_port.is_some() && !self.allow_immediate_quit {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.request_close(ctx);
            }
        }

        // Capture & blur background frame outside ctx.input closure to avoid RwLock self-deadlock
        let captured_screenshot = ctx.input(|i| {
            i.events.iter().find_map(|ev| {
                if let egui::Event::Screenshot { image, .. } = ev {
                    Some(Arc::clone(image))
                } else {
                    None
                }
            })
        });
        if let Some(image) = captured_screenshot {
            let blurred = box_blur_rgba(&image, 7, 3);
            self.blur_tex = Some(ctx.load_texture(
                "modal_backdrop_blur",
                blurred,
                egui::TextureOptions::LINEAR,
            ));
        }

        let traffic = self.state.sample_traffic();
        if self.last_history_sample_at.elapsed() >= Duration::from_secs(1) {
            self.last_history_sample_at = Instant::now();
            self.throughput_history
                .push_back((traffic.up_kbps, traffic.down_kbps));
            while self.throughput_history.len() > 60 {
                self.throughput_history.pop_front();
            }
        } else if let Some(last) = self.throughput_history.back_mut() {
            *last = (traffic.up_kbps, traffic.down_kbps);
        }

        // 1. TOP TITLE BAR: Seamless App-Colored Header, Vertically Centered Icon+Title & Working Logs/Settings/Close
        egui::TopBottomPanel::top("custom_app_titlebar")
            .frame(
                Frame::NONE
                    .fill(p.ground)
                    .inner_margin(Margin::symmetric(14, 10)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // Left Brand Cluster (Original App Icon + "xshared" centered against right action pills)
                    let brand_resp = ui
                        .scope_builder(
                            egui::UiBuilder::new().sense(egui::Sense::click_and_drag()),
                            |ui| {
                                ui.set_min_height(28.0);
                                ui.horizontal_centered(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.add(
                                        egui::Image::from_texture(&self.app_icon_tex)
                                            .fit_to_exact_size(Vec2::splat(22.0))
                                            .corner_radius(CornerRadius::same(6)),
                                    );
                                    ui.label(
                                        RichText::new("xshared")
                                            .size(16.0)
                                            .strong()
                                            .color(p.ink),
                                    );
                                });
                            },
                        )
                        .response;

                    if brand_resp.drag_started_by(egui::PointerButton::Primary) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }

                    // Right Action Cluster: Close, About Modal, Settings Modal, Logs Window
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        // Close Window Button
                        let close_resp = tile_button(ui, p.tile_alt, 8, 6, |ui| {
                            tabler_icon(ui, "x", 14.0, p.ink);
                        });
                        if close_resp.clicked() {
                            self.request_close(ctx);
                        }

                        // About Modal Trigger (replaces Minimize icon)
                        let about_resp = tile_button(ui, p.tile_alt, 8, 6, |ui| {
                            tabler_icon(ui, "info-circle", 14.0, p.accent);
                        })
                        .on_hover_text(self.tr("About xshared", "Tentang xshared"));
                        if about_resp.clicked() {
                            self.show_about_modal = true;
                        }

                        // Settings Window Trigger
                        let lbl_settings = self.tr("Settings", "Pengaturan");
                        let cfg_bg = if self.show_config_modal {
                            p.tile_active
                        } else {
                            p.tile
                        };
                        let cfg_resp = tile_button(ui, cfg_bg, 11, 6, |ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            tabler_icon(ui, "settings", 14.0, p.accent);
                            ui.label(
                                RichText::new(lbl_settings)
                                    .size(12.5)
                                    .strong()
                                    .color(p.ink),
                            );
                        });
                        if cfg_resp.clicked() {
                            self.show_config_modal = !self.show_config_modal;
                            if self.show_config_modal {
                                self.config_draft = Some(self.create_config_draft());
                            } else {
                                self.config_draft = None;
                            }
                        }

                        // Activity Logs New Window Trigger (without counting number)
                        let lbl_logs = self.tr("Logs", "Catatan");
                        let log_bg = if self.show_logs_window {
                            p.tile_active
                        } else {
                            p.tile
                        };
                        let log_resp = tile_button(ui, log_bg, 11, 6, |ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            tabler_icon(ui, "terminal", 14.0, p.ink_soft);
                            ui.label(
                                RichText::new(lbl_logs)
                                    .size(12.5)
                                    .strong()
                                    .color(p.ink),
                            );
                        });
                        if log_resp.clicked() {
                            self.show_logs_window = !self.show_logs_window;
                        }

                        // Remaining Middle Empty Titlebar Space: Draggable Window Area
                        let rem_w = ui.available_width();
                        if rem_w > 4.0 {
                            let (_rect, spacer_resp) = ui.allocate_exact_size(
                                Vec2::new(rem_w, 26.0),
                                egui::Sense::click_and_drag(),
                            );
                            if spacer_resp.drag_started_by(egui::PointerButton::Primary) {
                                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                            }
                        }
                    });
                });
            });

        // 2. BOTTOM STATUS BAR: Docked Flush at the Very Bottom Edge of the Window
        egui::TopBottomPanel::bottom("telemetry_status_bar")
            .frame(
                Frame::NONE
                    .fill(p.ground)
                    .inner_margin(Margin::symmetric(14, 6)),
            )
            .show(ctx, |ui| {
                if self.active_port.is_none() {
                    self.show_traffic_popover = false;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        tabler_icon(ui, "server", 11.5, p.ink_muted);
                        let inactive_msg = if self.has_ever_started {
                            self.tr("Server stopped", "Server berhenti")
                        } else {
                            self.tr("Server not started", "Server belum dijalankan")
                        };
                        ui.label(
                            RichText::new(inactive_msg)
                                .size(10.5)
                                .color(p.ink_muted),
                        );
                    });
                    return;
                }

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    // Clickable Throughput Telemetry Cluster: Upload Rate, Download Rate, and Inline 60s Dual Sparkline
                    let chart_trigger_bg = if self.show_traffic_popover {
                        p.tile_alt
                    } else {
                        Color32::TRANSPARENT
                    };
                    let chart_trigger_resp = ui
                        .scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
                            Frame::NONE
                                .fill(chart_trigger_bg)
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(Margin::symmetric(4, 2))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 7.0;

                                        // Minimalist Upload Rate (auto KB/s, MB/s, GB/s)
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 2.5;
                                            tabler_icon(ui, "arrow-up", 11.0, p.accent);
                                            ui.label(
                                                RichText::new(format_transfer_rate(traffic.up_kbps))
                                                    .size(10.5)
                                                    .color(p.ink_soft),
                                            );
                                        });

                                        // Minimalist Download Rate (auto KB/s, MB/s, GB/s)
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 2.5;
                                            tabler_icon(ui, "arrow-down", 11.0, p.success);
                                            ui.label(
                                                RichText::new(format_transfer_rate(
                                                    traffic.down_kbps,
                                                ))
                                                .size(10.5)
                                                .color(p.ink_soft),
                                            );
                                        });

                                        // Compact Inline 60s Dual-Curve Sparkline
                                        let (spark_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(46.0, 14.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().rect_filled(
                                            spark_rect,
                                            CornerRadius::same(4),
                                            p.tile,
                                        );
                                        paint_dual_throughput_chart(
                                            ui.painter(),
                                            spark_rect.shrink2(Vec2::new(2.0, 1.0)),
                                            &self.throughput_history,
                                            p.accent,
                                            p.success,
                                            1.35,
                                            38,
                                        );
                                    });
                                });
                        })
                        .response
                        .on_hover_text(self.tr(
                            "Click to toggle 60s Live Throughput Chart",
                            "Klik untuk menampilkan Grafik Kecepatan 60 Detik",
                        ));
                    if chart_trigger_resp.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if chart_trigger_resp.clicked() {
                        self.show_traffic_popover = !self.show_traffic_popover;
                    }

                    // Speed Limit Indicator Icon & Active Cap in Status Bar (clickable to open Settings)
                    let gauge_resp = ui
                        .scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                let active_limit = traffic.speed_limit_kbps;
                                let gauge_color = if active_limit > 0 {
                                    p.accent
                                } else {
                                    p.ink_muted
                                };
                                let limit_label = if active_limit > 0 {
                                    format_speed_limit_badge(active_limit)
                                } else {
                                    self.tr("No Limit", "Tanpa Batas").to_string()
                                };
                                tabler_icon(ui, "gauge", 11.0, gauge_color);
                                ui.label(
                                    RichText::new(limit_label)
                                        .size(10.5)
                                        .color(if active_limit > 0 {
                                            p.ink_soft
                                        } else {
                                            p.ink_muted
                                        }),
                                );
                            });
                        })
                        .response
                        .on_hover_text(self.tr(
                            "Click to configure speed limit",
                            "Klik untuk mengatur batas kecepatan",
                        ));
                    if gauge_resp.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if gauge_resp.clicked() {
                        self.show_config_modal = true;
                        self.config_draft = Some(self.create_config_draft());
                    }

                    // Live Connected Visitors Indicator (clickable to open Connected Devices & Session Inspector modal)
                    let visitors = traffic.connected_visitors;
                    let visitor_color = if visitors > 0 {
                        p.status_ok
                    } else {
                        p.ink_muted
                    };
                    let visitor_tooltip = match self.lang {
                        AppLang::En => format!(
                            "{} connected browser visitor(s). Click to inspect devices & sessions.",
                            visitors
                        ),
                        AppLang::Id => format!(
                            "{} pengunjung browser terhubung. Klik untuk melihat perangkat & sesi.",
                            visitors
                        ),
                    };
                    let visitors_resp = ui
                        .scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                tabler_icon(ui, "users", 11.0, visitor_color);
                                ui.label(
                                    RichText::new(visitors.to_string())
                                        .size(10.5)
                                        .color(if visitors > 0 {
                                            p.ink_soft
                                        } else {
                                            p.ink_muted
                                        }),
                                );
                            });
                        })
                        .response
                        .on_hover_text(visitor_tooltip);
                    if visitors_resp.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if visitors_resp.clicked() {
                        self.show_traffic_popover = false;
                        self.show_clients_modal = true;
                    }

                    // Minimalist Security & Access Mode Indicator on the Right
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let locked =
                            self.password_enabled && !self.password_input.trim().is_empty();
                        let mode_suffix = match self.access_mode {
                            AccessMode::ReadWrite => "",
                            AccessMode::ReadOnly => {
                                self.tr(" · Read-Only", " · Hanya Baca")
                            }
                            AccessMode::DropBox => {
                                self.tr(" · Drop-Box", " · Kotak Masuk")
                            }
                        };
                        let base_label = if locked {
                            self.tr("HTTPS + Password", "HTTPS + Sandi")
                        } else {
                            self.tr("HTTPS LAN", "HTTPS LAN")
                        };
                        let full_label = format!("{}{}", base_label, mode_suffix);
                        ui.label(RichText::new(full_label).size(10.5).color(p.ink_muted));
                        tabler_icon(
                            ui,
                            if locked { "lock" } else { "lock-open" },
                            11.0,
                            if locked { p.accent } else { p.ink_muted },
                        );
                    });
                });
            });

        // 3. CENTRAL MAIN BOARD
        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(p.ground)
                    .inner_margin(Margin::symmetric(14, 4)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                let avail_w = ui.available_width();

                // Primary Hero Tile: HTTPS LAN URL with Inline Copy Icon (morphs to check) + Default QR Code + Stop Server at Bottom
                let is_running = self.active_port.is_some();
                let run_target = if is_running { 1.0 } else { 0.0 };
                let run_anim = animate_spring_f32(
                    ctx,
                    egui::Id::new("hero_server_run_transition"),
                    run_target,
                    22.0,
                    0.85,
                    Some(run_target),
                )
                .clamp(0.0, 1.0);
                let hero_accent = if self.vibrancy_active {
                    Color32::from_rgba_unmultiplied(
                        p.accent.r(),
                        p.accent.g(),
                        p.accent.b(),
                        if p.is_dark { 168 } else { 176 },
                    )
                } else {
                    p.accent
                };
                let hero_bg = lerp_color(p.tile, hero_accent, run_anim);
                let hero_fg = lerp_color(p.ink, p.accent_ink, run_anim);
                let hero_pad_x = (17.0 + run_anim).round() as i8;
                let hero_pad_y = (14.0 + 2.0 * run_anim).round() as i8;

                let is_copied_active = self
                    .copied_until
                    .map(|until| Instant::now() < until)
                    .unwrap_or(false);
                if is_copied_active {
                    ctx.request_repaint_after(Duration::from_millis(80));
                }
                let copy_target = if is_copied_active { 1.0 } else { 0.0 };
                let copy_anim = animate_spring_f32(
                    ctx,
                    egui::Id::new("copy_check_microtransition"),
                    copy_target,
                    28.0,
                    0.82,
                    Some(copy_target),
                )
                .clamp(0.0, 1.0);

                dialog_frame(hero_bg, hero_pad_x, hero_pad_y).show(ui, |ui| {
                    let inner_w = avail_w - (hero_pad_x as f32 * 2.0);
                    ui.set_width(inner_w);
                    let active_tunnel_url = self.state.get_tunnel_url();
                    if active_tunnel_url.is_none()
                        && self.hero_url_mode == HeroUrlMode::PublicTunnel
                    {
                        self.hero_url_mode = HeroUrlMode::LanIp;
                    }
                    if self.hero_url_mode != self.prev_hero_url_mode {
                        self.prev_hero_url_mode = self.hero_url_mode;
                        reset_spring_f32(ctx, egui::Id::new("hero_mode_transition_spring"), 0.0);
                    }
                    let mode_t = animate_spring_f32(
                        ctx,
                        egui::Id::new("hero_mode_transition_spring"),
                        1.0,
                        28.0,
                        0.84,
                        Some(1.0),
                    );
                    let mode_opacity = mode_t.clamp(0.0, 1.0);
                    let mode_slide = ((1.0 - mode_t) * 8.0).max(0.0);
                    let displayed_url = if let Some(port) = self.active_port {
                        match self.hero_url_mode {
                            HeroUrlMode::LanIp => format!("https://{}:{}", self.lan_ip, port),
                            HeroUrlMode::Mdns => format!("https://xshared.local:{}", port),
                            HeroUrlMode::PublicTunnel => active_tunnel_url
                                .clone()
                                .unwrap_or_else(|| format!("https://{}:{}", self.lan_ip, port)),
                        }
                    } else {
                        String::new()
                    };

                    ui.allocate_ui(Vec2::new(inner_w, 30.0), |ui| {
                        ui.set_max_width(inner_w);
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let hero_icon = if is_running {
                                if self.hero_url_mode == HeroUrlMode::PublicTunnel
                                    && active_tunnel_url.is_some()
                                {
                                    "world"
                                } else {
                                    "lock"
                                }
                            } else if self.has_ever_started {
                                "alert-circle"
                            } else {
                                "server"
                            };
                            let hero_icon_c = if is_running {
                                hero_fg
                            } else if self.has_ever_started {
                                p.status_err
                            } else {
                                p.accent
                            };
                            tabler_icon(ui, hero_icon, 20.0, hero_icon_c);
                            let headline = if self.active_port.is_some() {
                                displayed_url.clone()
                            } else if self.has_ever_started {
                                self.tr("HTTPS Server Stopped", "Server HTTPS Berhenti")
                                    .to_string()
                            } else {
                                self.tr("HTTPS Server Not Started", "Server HTTPS Belum Dimulai")
                                    .to_string()
                            };
                            let headline_size = if headline.len() > 28 { 15.5 } else { 21.0 };
                            let copy_reserved = if self.active_port.is_some() { 40.0 } else { 0.0 };
                            let label_max_w = (ui.available_width() - copy_reserved).max(80.0);
                            ui.scope(|ui| {
                                ui.set_max_width(label_max_w);
                                ui.set_opacity(mode_opacity);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.add_space(mode_slide);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&headline)
                                                .size(headline_size)
                                                .strong()
                                                .color(hero_fg),
                                        )
                                        .truncate(),
                                    );
                                });
                            });

                            // Inline Copy Icon right next to the HTTPS LAN / mDNS / Public URL (morphs to Check for 2 seconds)
                            if self.active_port.is_some() {
                                let copy_target_url = displayed_url.clone();
                                let copy_btn_bg = lerp_color(p.ground, p.tile_alt, copy_anim);
                                let copy_icon_color = lerp_color(p.ink, p.status_ok, copy_anim);
                                let copy_icon_name = if is_copied_active { "check" } else { "copy" };
                                let copy_icon_resp = tile_button(ui, copy_btn_bg, 8, 6, |ui| {
                                    tabler_icon(ui, copy_icon_name, 15.0, copy_icon_color);
                                })
                                .on_hover_text(
                                    self.tr("Copy active HTTPS URL", "Salin URL HTTPS aktif"),
                                );
                                if copy_icon_resp.clicked() {
                                    ctx.copy_text(copy_target_url);
                                    self.copied_until =
                                        Some(Instant::now() + Duration::from_secs(2));
                                    self.play_sound(audio::Cue::CopyLink);
                                }
                            }
                        });
                    });

                    let subtitle = if is_running {
                        if self.hero_url_mode == HeroUrlMode::PublicTunnel
                            && active_tunnel_url.is_some()
                        {
                            self.tr(
                                "Public HTTPS tunnel active. Anyone with this link can reach your board from outside local Wi-Fi.",
                                "Terowongan publik HTTPS aktif. Siapa pun dengan tautan ini dapat mengakses papan berkas dari luar Wi-Fi lokal.",
                            )
                        } else if self.hero_url_mode == HeroUrlMode::Mdns {
                            self.tr(
                                "ZeroConf mDNS address active. Open xshared.local on any device supporting Bonjour/mDNS.",
                                "Alamat ZeroConf mDNS aktif. Buka xshared.local pada perangkat mana pun yang mendukung Bonjour/mDNS.",
                            )
                        } else {
                            self.tr(
                                "HTTPS active by default. Open this address in any browser on the same local network.",
                                "HTTPS aktif secara bawaan. Buka alamat ini di browser perangkat mana pun di jaringan lokal.",
                            )
                        }
                    } else if self.has_ever_started {
                        self.tr(
                            "File sharing is currently stopped. Click Start Server to resume sharing over HTTPS.",
                            "Berbagi berkas sedang dihentikan. Klik Jalankan Server untuk kembali membagikan folder melalui HTTPS.",
                        )
                    } else {
                        self.tr(
                            "Ready to share your folder over encrypted HTTPS. Review your folder below and click Start Server.",
                            "Siap membagikan folder melalui koneksi terenkripsi HTTPS. Periksa folder di bawah lalu klik Jalankan Server.",
                        )
                    };
                    ui.scope(|ui| {
                        ui.set_opacity(mode_opacity);
                        ui.add(
                            egui::Label::new(RichText::new(subtitle).size(13.0).color(hero_fg))
                                .wrap(),
                        );
                    });

                    // Default QR Code Section inside the Primary Hero Component (with LAN IP / .local / Public switcher)
                    if self.active_port.is_some() {
                        let qr_url = displayed_url.clone();
                        ui.add_space(10.0);
                        tile_frame(p.ground, 14, 14).show(ui, |ui| {
                            let qr_box_w = inner_w - 28.0;
                            ui.set_width(qr_box_w);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 14.0;
                                let qr_svg = render_qr_svg(&qr_url, "#161413", "#FAF8F5");
                                if !qr_svg.is_empty() {
                                    let qr_uri = format!("bytes://qr/{}.svg", qr_url);
                                    ui.scope(|ui| {
                                        ui.set_opacity(mode_opacity);
                                        ui.add_space(mode_slide * 0.5);
                                        ui.add(
                                            egui::Image::from_bytes(qr_uri, qr_svg.into_bytes())
                                                .fit_to_exact_size(Vec2::splat(132.0))
                                                .corner_radius(CornerRadius::same(12)),
                                        );
                                    });
                                }

                                ui.vertical(|ui| {
                                    ui.set_max_width((qr_box_w - 150.0).max(120.0));
                                    ui.spacing_mut().item_spacing.y = 6.0;
                                    ui.scope(|ui| {
                                        ui.set_opacity(mode_opacity);
                                        ui.horizontal(|ui| {
                                            ui.add_space(mode_slide * 0.5);
                                            tabler_icon(ui, "qrcode", 16.0, p.accent);
                                            let qr_heading = if self.hero_url_mode
                                                == HeroUrlMode::PublicTunnel
                                                && active_tunnel_url.is_some()
                                            {
                                                self.tr(
                                                    "Scan Public Tunnel QR",
                                                    "Pindai QR Terowongan Publik",
                                                )
                                            } else if self.hero_url_mode == HeroUrlMode::Mdns {
                                                self.tr(
                                                    "Scan xshared.local QR",
                                                    "Pindai QR xshared.local",
                                                )
                                            } else {
                                                self.tr(
                                                    "Scan to Open LAN Board",
                                                    "Pindai untuk Membuka Papan LAN",
                                                )
                                            };
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(qr_heading)
                                                        .size(14.5)
                                                        .strong()
                                                        .color(p.ink),
                                                )
                                                .wrap(),
                                            );
                                        });
                                    });
                                    let qr_desc = if self.hero_url_mode
                                        == HeroUrlMode::PublicTunnel
                                        && active_tunnel_url.is_some()
                                    {
                                        self.tr(
                                            "Accessible from any network over HTTPS tunnel.",
                                            "Dapat diakses dari jaringan mana pun melalui terowongan HTTPS.",
                                        )
                                    } else {
                                        self.tr(
                                            "Point your phone or tablet camera at this QR code while connected to the same Wi-Fi.",
                                            "Arahkan kamera ponsel atau tablet Anda ke kode QR ini saat terhubung ke Wi-Fi yang sama.",
                                        )
                                    };
                                    ui.scope(|ui| {
                                        ui.set_opacity(mode_opacity);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(qr_desc)
                                                    .size(12.0)
                                                    .color(p.ink_soft),
                                            )
                                            .wrap(),
                                        );
                                    });

                                    // Address mode pills: LAN IP | .local | Public (when tunnel active)
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        let lan_sel = self.hero_url_mode == HeroUrlMode::LanIp;
                                        let lan_t = animate_spring_f32(
                                            ctx,
                                            egui::Id::new("hero_pill_lan_spring"),
                                            if lan_sel { 1.0 } else { 0.0 },
                                            26.0,
                                            0.85,
                                            Some(if lan_sel { 1.0 } else { 0.0 }),
                                        )
                                        .clamp(0.0, 1.0);
                                        let lan_bg = lerp_color(p.tile_alt, p.accent, lan_t);
                                        let lan_fg = lerp_color(p.ink, p.accent_ink, lan_t);
                                        let lan_btn = tile_button(ui, lan_bg, 8, 4, |ui| {
                                            ui.spacing_mut().item_spacing.x = 3.5;
                                            tabler_icon(ui, "wifi", 12.0, lan_fg);
                                            ui.label(
                                                RichText::new(self.tr("LAN IP", "IP LAN"))
                                                    .size(11.0)
                                                    .strong()
                                                    .color(lan_fg),
                                            );
                                        });
                                        if lan_btn.clicked() {
                                            self.hero_url_mode = HeroUrlMode::LanIp;
                                        }

                                        let mdns_sel = self.hero_url_mode == HeroUrlMode::Mdns;
                                        let mdns_t = animate_spring_f32(
                                            ctx,
                                            egui::Id::new("hero_pill_mdns_spring"),
                                            if mdns_sel { 1.0 } else { 0.0 },
                                            26.0,
                                            0.85,
                                            Some(if mdns_sel { 1.0 } else { 0.0 }),
                                        )
                                        .clamp(0.0, 1.0);
                                        let mdns_bg = lerp_color(p.tile_alt, p.accent, mdns_t);
                                        let mdns_fg = lerp_color(p.ink, p.accent_ink, mdns_t);
                                        let mdns_btn = tile_button(ui, mdns_bg, 8, 4, |ui| {
                                            ui.spacing_mut().item_spacing.x = 3.5;
                                            tabler_icon(ui, "server", 12.0, mdns_fg);
                                            ui.label(
                                                RichText::new(".local")
                                                    .size(11.0)
                                                    .strong()
                                                    .color(mdns_fg),
                                            );
                                        });
                                        if mdns_btn.clicked() {
                                            self.hero_url_mode = HeroUrlMode::Mdns;
                                        }

                                        if active_tunnel_url.is_some() {
                                            let pub_sel =
                                                self.hero_url_mode == HeroUrlMode::PublicTunnel;
                                            let pub_t = animate_spring_f32(
                                                ctx,
                                                egui::Id::new("hero_pill_pub_spring"),
                                                if pub_sel { 1.0 } else { 0.0 },
                                                26.0,
                                                0.85,
                                                Some(if pub_sel { 1.0 } else { 0.0 }),
                                            )
                                            .clamp(0.0, 1.0);
                                            let pub_bg = lerp_color(p.tile_alt, p.accent, pub_t);
                                            let pub_fg = lerp_color(p.ink, p.accent_ink, pub_t);
                                            let pub_btn = tile_button(ui, pub_bg, 8, 4, |ui| {
                                                ui.spacing_mut().item_spacing.x = 3.5;
                                                tabler_icon(ui, "world", 12.0, pub_fg);
                                                ui.label(
                                                    RichText::new(self.tr("Public", "Publik"))
                                                        .size(11.0)
                                                        .strong()
                                                        .color(pub_fg),
                                                );
                                            });
                                            if pub_btn.clicked() {
                                                self.hero_url_mode = HeroUrlMode::PublicTunnel;
                                            }
                                        }
                                    });

                                    if active_tunnel_url.is_none() && self.tunnel_enabled {
                                        if let Some(status_txt) = self.state.get_tunnel_status() {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 5.0;
                                                tabler_icon(ui, "world", 12.5, p.accent);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(status_txt)
                                                            .size(11.0)
                                                            .color(p.accent),
                                                    )
                                                    .truncate(),
                                                );
                                            });
                                        }
                                    }
                                });
                            });
                        });
                    }

                    ui.add_space(10.0);

                    // Live Uptime Indicator on the Left + Stop Server Button (with shadow) on the Far Right
                    ui.horizontal(|ui| {
                        let status_badge_fill = lerp_color(p.tile_alt, p.ground, run_anim);
                        let status_badge_fg = lerp_color(p.ink_soft, p.ink, run_anim);
                        let status_badge_icon_c = lerp_color(p.status_err, p.accent, run_anim);
                        if self.active_port.is_some() {
                            if let Some(started) = self.started_at {
                                let uptime_str = format_uptime(started.elapsed());
                                tile_frame(status_badge_fill, 12, 8).show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        tabler_icon(ui, "clock", 14.0, status_badge_icon_c);
                                        ui.label(
                                            RichText::new(uptime_str)
                                                .size(12.5)
                                                .strong()
                                                .color(status_badge_fg),
                                        );
                                    });
                                });
                            }

                            let lbl_scratchpad = self.tr("Scratchpad", "Papan Teks");
                            let scratch_resp = tile_button(ui, status_badge_fill, 12, 8, |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                tabler_icon(ui, "clipboard-text", 14.0, p.accent);
                                ui.label(
                                    RichText::new(lbl_scratchpad)
                                        .size(12.5)
                                        .strong()
                                        .color(status_badge_fg),
                                );
                            });
                            if scratch_resp.clicked() {
                                self.clipboard_input = self.state.get_clipboard_snapshot().0;
                                self.show_clipboard_modal = true;
                            }

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let lbl_stop = self.tr("Stop Server", "Hentikan Server");
                                    let stop_red = Color32::from_rgb(185, 28, 28);
                                    let stop_shadow = egui::Shadow {
                                        offset: [0, 4],
                                        blur: 12,
                                        spread: 0,
                                        color: Color32::from_rgba_unmultiplied(15, 10, 8, 125),
                                    };
                                    let stop_resp = tile_button_with_shadow(
                                        ui,
                                        stop_red,
                                        14,
                                        8,
                                        stop_shadow,
                                        |ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            tabler_icon(ui, "player-stop", 15.0, Color32::WHITE);
                                            ui.label(
                                                RichText::new(lbl_stop)
                                                    .size(13.0)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            );
                                        },
                                    );
                                    if stop_resp.clicked() {
                                        self.stop_server();
                                    }
                                },
                            );
                        } else {
                            tile_frame(status_badge_fill, 12, 8).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let badge_icon_c = if self.has_ever_started {
                                        p.status_err
                                    } else {
                                        p.accent
                                    };
                                    let badge_label = if self.has_ever_started {
                                        self.tr("Stopped", "Berhenti")
                                    } else {
                                        self.tr("Not Started", "Belum Dimulai")
                                    };
                                    tabler_icon(ui, "server", 14.0, badge_icon_c);
                                    ui.label(
                                        RichText::new(badge_label)
                                            .size(12.5)
                                            .strong()
                                            .color(status_badge_fg),
                                    );
                                });
                            });

                            let lbl_scratchpad = self.tr("Scratchpad", "Papan Teks");
                            let scratch_resp = tile_button(ui, status_badge_fill, 12, 8, |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                tabler_icon(ui, "clipboard-text", 14.0, p.accent);
                                ui.label(
                                    RichText::new(lbl_scratchpad)
                                        .size(12.5)
                                        .strong()
                                        .color(status_badge_fg),
                                );
                            });
                            if scratch_resp.clicked() {
                                self.clipboard_input = self.state.get_clipboard_snapshot().0;
                                self.show_clipboard_modal = true;
                            }

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let lbl_start = self.tr("Start Server", "Jalankan Server");
                                    let start_resp = tile_button(ui, p.accent, 16, 8, |ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        tabler_icon(ui, "player-play", 16.0, p.accent_ink);
                                        ui.label(
                                            RichText::new(lbl_start)
                                                .size(13.5)
                                                .strong()
                                                .color(p.accent_ink),
                                        );
                                    });
                                    if start_resp.clicked() {
                                        self.start_server();
                                    }
                                },
                            );
                        }
                    });
                });

                // Active Shared Folder Tile (Quick Summary + Quick Change Folder button, vertically centered)
                tile_frame(p.tile, 16, 12).show(ui, |ui| {
                    let row_w = avail_w - 32.0;
                    ui.set_width(row_w);
                    ui.horizontal(|ui| {
                        ui.allocate_ui(Vec2::new((row_w - 110.0).max(160.0), 28.0), |ui| {
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                tabler_icon(ui, "folder-open", 18.0, p.accent);
                                let folder_label = if self.mount_paths.len() > 1 {
                                    format!(
                                        "{}  +{}",
                                        self.primary_folder(),
                                        self.mount_paths.len() - 1
                                    )
                                } else {
                                    self.primary_folder()
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(folder_label)
                                            .size(13.5)
                                            .strong()
                                            .color(p.ink),
                                    )
                                    .truncate(),
                                );
                            });
                        });

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let lbl_change = self.tr("Change...", "Ubah...");
                            let pick_resp = tile_button(ui, p.tile_alt, 10, 6, |ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                tabler_icon(ui, "folder", 14.0, p.accent);
                                ui.label(
                                    RichText::new(lbl_change)
                                        .size(12.5)
                                        .strong()
                                        .color(p.ink),
                                );
                            });
                            if pick_resp.clicked() {
                                if let Some(picked) = rfd::FileDialog::new().pick_folder() {
                                    let picked_path = picked.display().to_string();
                                    if let Some(first) = self.mount_paths.first_mut() {
                                        *first = picked_path;
                                    } else {
                                        self.mount_paths.push(picked_path);
                                    }
                                    let _ = self.sync_config_to_server();
                                    self.persist_config();
                                    self.state.push_log(
                                        "FOLDER",
                                        format!("Shared folder: {}", self.primary_folder()),
                                    );
                                }
                            }
                        });
                    });
                });

                if let Some(err) = &self.status_error {
                    tile_frame(p.status_err, 14, 10).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            tabler_icon(ui, "alert-circle", 16.0, p.accent_ink);
                            ui.label(RichText::new(err).size(13.0).strong().color(p.accent_ink));
                        });
                    });
                }
            });

        // ANCHORED 60-SECOND THROUGHPUT SPARKLINE POPOVER CARD ABOVE BOTTOM TELEMETRY BAR
        if self.show_traffic_popover && !self.was_traffic_popover_open {
            self.was_traffic_popover_open = true;
            reset_spring_f32(ctx, egui::Id::new("traffic_popover_spring"), 0.0);
        } else if !self.show_traffic_popover && self.was_traffic_popover_open {
            self.was_traffic_popover_open = false;
        }

        if self.show_traffic_popover {
            let pop_t = animate_spring_f32(
                ctx,
                egui::Id::new("traffic_popover_spring"),
                1.0,
                28.0,
                0.84,
                Some(0.0),
            );
            let pop_opacity = pop_t.clamp(0.0, 1.0);
            let screen = ctx.screen_rect();
            let card_w = (screen.width() - 28.0).clamp(280.0, 384.0);
            let y_slide = (1.0 - pop_opacity) * 8.0;
            let anchor_pos = egui::pos2(14.0, (screen.bottom() - 224.0 + y_slide).max(46.0));
            let peak_kbps = throughput_peak_kbps(&self.throughput_history);

            let area_resp = egui::Area::new(egui::Id::new("desktop_throughput_popover_card"))
                .order(egui::Order::Foreground)
                .fixed_pos(anchor_pos)
                .show(ctx, |ui| {
                    ui.set_opacity(pop_opacity);
                    ui.set_width(card_w);
                    dialog_frame(p.tile_alt, 14, 12).show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);

                        ui.horizontal(|ui| {
                            tabler_icon(ui, "activity", 15.0, p.accent);
                            ui.label(
                                RichText::new(self.tr(
                                    "Live Throughput (60s)",
                                    "Trafik Langsung (60d)",
                                ))
                                .size(13.0)
                                .strong()
                                .color(p.ink),
                            );

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let close_resp = tile_button(ui, p.tile, 6, 3, |ui| {
                                        tabler_icon(ui, "x", 12.0, p.ink);
                                    });
                                    if close_resp.clicked() {
                                        self.show_traffic_popover = false;
                                    }

                                    let peak_text = format!(
                                        "{}: {}",
                                        self.tr("Peak", "Puncak"),
                                        format_transfer_rate(peak_kbps)
                                    );
                                    ui.label(
                                        RichText::new(peak_text)
                                            .size(11.0)
                                            .strong()
                                            .color(p.ink_soft),
                                    );
                                },
                            );
                        });

                        // Main 60s Dual-Line Area Chart Canvas
                        let chart_w = (card_w - 28.0).max(180.0);
                        let (chart_rect, _) =
                            ui.allocate_exact_size(Vec2::new(chart_w, 78.0), egui::Sense::hover());
                        ui.painter()
                            .rect_filled(chart_rect, CornerRadius::same(10), p.ground);

                        // Horizontal mid-line reference guide inside the chart stage
                        let mid_y = chart_rect.center().y;
                        ui.painter().line_segment(
                            [
                                egui::pos2(chart_rect.left() + 6.0, mid_y),
                                egui::pos2(chart_rect.right() - 6.0, mid_y),
                            ],
                            Stroke::new(1.0, p.tile),
                        );

                        paint_dual_throughput_chart(
                            ui.painter(),
                            chart_rect.shrink2(Vec2::new(6.0, 5.0)),
                            &self.throughput_history,
                            p.accent,
                            p.success,
                            1.85,
                            46,
                        );

                        // Legend + Current Upload/Download Rates & Session Totals
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;

                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                tabler_icon(ui, "arrow-up", 12.5, p.accent);
                                ui.label(
                                    RichText::new(format!(
                                        "{}: {}",
                                        self.tr("Up", "Unggah"),
                                        format_transfer_rate(traffic.up_kbps)
                                    ))
                                    .size(11.5)
                                    .strong()
                                    .color(p.ink),
                                );
                            });

                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                tabler_icon(ui, "arrow-down", 12.5, p.success);
                                ui.label(
                                    RichText::new(format!(
                                        "{}: {}",
                                        self.tr("Down", "Unduh"),
                                        format_transfer_rate(traffic.down_kbps)
                                    ))
                                    .size(11.5)
                                    .strong()
                                    .color(p.ink),
                                );
                            });
                        });

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let up_total = format!(
                                "{}: {}",
                                self.tr("Total Up", "Total Unggah"),
                                format_total_bytes(traffic.total_up_bytes)
                            );
                            let down_total = format!(
                                "{}: {}",
                                self.tr("Total Down", "Total Unduh"),
                                format_total_bytes(traffic.total_down_bytes)
                            );
                            ui.label(RichText::new(up_total).size(11.0).color(p.ink_soft));
                            ui.label(RichText::new("·").size(11.0).color(p.ink_muted));
                            ui.label(RichText::new(down_total).size(11.0).color(p.ink_soft));
                            if let Some(free_bytes) = traffic.free_disk_bytes {
                                ui.label(RichText::new("·").size(11.0).color(p.ink_muted));
                                let disk_str = format!(
                                    "{} {}",
                                    format_bytes_compact(free_bytes),
                                    self.tr("free", "tersisa")
                                );
                                ui.label(RichText::new(disk_str).size(11.0).color(p.ink_soft));
                            }
                        });
                    });
                });

            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.show_traffic_popover = false;
            } else if ctx.input(|i| i.pointer.any_pressed()) {
                if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                    let status_bar_top = screen.bottom() - 32.0;
                    if !area_resp.response.rect.contains(pos) && pos.y < status_bar_top {
                        self.show_traffic_popover = false;
                    }
                }
            }
        }

        // GLOBAL BLURRED BACKDROP LAYER FOR ACTIVE MODALS (with second-order spring entrance: scale 0.96 -> 1.0 & opacity fade-in)
        let any_modal_open = self.show_about_modal
            || self.show_quit_modal
            || self.show_clipboard_modal
            || self.show_clients_modal;
        let ready_to_render_modals = if any_modal_open && !self.was_modal_open {
            self.was_modal_open = true;
            reset_spring_f32(ctx, egui::Id::new("modal_backdrop_spring"), 0.0);
            reset_spring_f32(ctx, egui::Id::new("config_modal_spring"), 0.0);
            reset_spring_f32(ctx, egui::Id::new("about_modal_spring"), 0.0);
            reset_spring_f32(ctx, egui::Id::new("quit_modal_spring"), 0.0);
            reset_spring_f32(ctx, egui::Id::new("clipboard_modal_spring"), 0.0);
            reset_spring_f32(ctx, egui::Id::new("clients_modal_spring"), 0.0);
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            ctx.request_repaint();
            false
        } else if !any_modal_open && self.was_modal_open {
            self.was_modal_open = false;
            self.blur_tex = None;
            false
        } else {
            any_modal_open
        };

        if ready_to_render_modals {
            let backdrop_t = animate_spring_f32(
                ctx,
                egui::Id::new("modal_backdrop_spring"),
                1.0,
                28.0,
                0.85,
                Some(0.0),
            )
            .clamp(0.0, 1.0);
            let screen_rect = ctx.screen_rect();
            egui::Area::new(egui::Id::new("global_modal_blur_backdrop"))
                .order(egui::Order::Middle)
                .fixed_pos(screen_rect.min)
                .interactable(false)
                .show(ctx, |ui| {
                    if let Some(tex) = &self.blur_tex {
                        let img_alpha = (255.0 * backdrop_t).round() as u8;
                        ui.painter().image(
                            tex.id(),
                            screen_rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::from_rgba_unmultiplied(255, 255, 255, img_alpha),
                        );
                    }
                    let tint_alpha = (135.0 * backdrop_t).round() as u8;
                    let tint = if p.is_dark {
                        Color32::from_rgba_unmultiplied(18, 16, 15, tint_alpha)
                    } else {
                        Color32::from_rgba_unmultiplied(245, 240, 232, tint_alpha)
                    };
                    ui.painter().rect_filled(screen_rect, CornerRadius::ZERO, tint);
                });
        }

        // SETTINGS / CONFIGURATION WINDOW (Separate OS Viewport Window)
        if self.show_config_modal {
            let cfg_win_title = self
                .tr("xshared - Configuration", "xshared - Konfigurasi")
                .to_string();
            let cfg_heading = self.tr("Configuration", "Konfigurasi").to_string();
            let lbl_save_apply = self.tr("Save & Apply", "Simpan & Terapkan").to_string();
            let is_id_ui = self.lang == AppLang::Id;
            let tr_cfg = |en: &'static str, id: &'static str| if is_id_ui { id } else { en };
            let active_port = self.active_port;
            let lan_ip = self.lan_ip.clone();
            let mut draft = self
                .config_draft
                .take()
                .unwrap_or_else(|| self.create_config_draft());
            let mut apply_pending_draft = false;
            let mut keep_open = self.show_config_modal;

            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("xshared_config_viewport"),
                egui::ViewportBuilder::default()
                    .with_title(&cfg_win_title)
                    .with_inner_size([430.0, 580.0])
                    .with_min_inner_size([380.0, 440.0])
                    .with_transparent(true)
                    .with_fullsize_content_view(true)
                    .with_titlebar_shown(false)
                    .with_title_shown(false)
                    .with_titlebar_buttons_shown(false),
                |ctx, _class| {
                    let cfg_vibrancy = apply_native_vibrancy_to_viewport_title(&cfg_win_title, is_dark);
                    let cfg_p =
                        CukupBoardPalette::from_is_dark_with_vibrancy(is_dark, cfg_vibrancy);
                    apply_board_visuals(ctx, &cfg_p);
                    let p = cfg_p;
                    if ctx.input(|i| i.viewport().close_requested()) {
                        keep_open = false;
                    }

                    egui::TopBottomPanel::top("config_window_top")
                        .show_separator_line(false)
                        .frame(
                            Frame::NONE
                                .fill(p.ground)
                                .inner_margin(Margin::symmetric(16, 12)),
                        )
                        .show(ctx, |ui| {
                            ui.horizontal(|ui| {
                                let title_resp = ui
                                    .scope_builder(
                                        egui::UiBuilder::new().sense(egui::Sense::click_and_drag()),
                                        |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 8.0;
                                                tabler_icon(ui, "settings", 18.0, p.accent);
                                                ui.label(
                                                    RichText::new(&cfg_heading)
                                                        .size(16.0)
                                                        .strong()
                                                        .color(p.ink),
                                                );
                                            });
                                        },
                                    )
                                    .response;
                                if title_resp.drag_started_by(egui::PointerButton::Primary) {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                                }

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let close_resp = tile_button(ui, p.tile_alt, 8, 5, |ui| {
                                            tabler_icon(ui, "x", 14.0, p.ink);
                                        });
                                        if close_resp.hovered() {
                                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if close_resp.clicked() {
                                            keep_open = false;
                                        }

                                        let rem_w = ui.available_width();
                                        if rem_w > 4.0 {
                                            let (_rect, spacer_resp) = ui.allocate_exact_size(
                                                Vec2::new(rem_w, 24.0),
                                                egui::Sense::click_and_drag(),
                                            );
                                            if spacer_resp
                                                .drag_started_by(egui::PointerButton::Primary)
                                            {
                                                ctx.send_viewport_cmd(
                                                    egui::ViewportCommand::StartDrag,
                                                );
                                            }
                                        }
                                    },
                                );
                            });
                            let rect = ui.max_rect();
                            ui.painter().hline(
                                rect.x_range(),
                                rect.bottom() + 11.0,
                                Stroke::new(1.0, p.tile_alt),
                            );
                        });

                    egui::TopBottomPanel::bottom("config_window_bottom")
                        .show_separator_line(false)
                        .frame(
                            Frame::NONE
                                .fill(p.ground)
                                .inner_margin(Margin::symmetric(16, 10)),
                        )
                        .show(ctx, |ui| {
                            let rect = ui.max_rect();
                            ui.painter().hline(
                                rect.x_range(),
                                rect.top() - 9.0,
                                Stroke::new(1.0, p.tile_alt),
                            );
                            ui.horizontal(|ui| {
                                let apply_resp = tile_button(ui, p.accent, 14, 7, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        tabler_icon(ui, "check", 14.0, p.accent_ink);
                                        ui.label(
                                            RichText::new(&lbl_save_apply)
                                                .size(13.0)
                                                .strong()
                                                .color(p.accent_ink),
                                        );
                                    });
                                });
                                if apply_resp.clicked() {
                                    apply_pending_draft = true;
                                    keep_open = false;
                                }
                            });
                        });

                    egui::CentralPanel::default()
                        .frame(
                            Frame::NONE
                                .fill(p.ground)
                                .inner_margin(Margin::symmetric(16, 12)),
                        )
                        .show(ctx, |ui| {
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);

                        // 1. Appearance Mode (System / Dark / Light)
                        ui.label(
                            RichText::new(tr_cfg("Appearance Mode", "Mode Tampilan"))
                                .size(12.0)
                                .strong()
                                .color(p.ink_soft),
                        );
                        ui.horizontal(|ui| {
                            for option in [ColorMode::System, ColorMode::Dark, ColorMode::Light] {
                                let selected = draft.mode == option;
                                let bg = if selected { p.accent } else { p.tile_alt };
                                let fg = if selected { p.accent_ink } else { p.ink };

                                let resp = tile_button(ui, bg, 11, 6, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        tabler_icon(ui, option.icon_name(), 14.0, fg);
                                        ui.label(
                                            RichText::new(option.label())
                                                .size(12.5)
                                                .strong()
                                                .color(fg),
                                        );
                                    });
                                });
                                if resp.clicked() && !selected {
                                    draft.mode = option;
                                    audio::play(audio::Cue::ButtonClick, draft.sound_enabled);
                                }
                            }
                        });

                        // 2. Language (English Default / Bahasa Indonesia)
                        ui.label(
                            RichText::new(tr_cfg("Language", "Bahasa"))
                                .size(12.0)
                                .strong()
                                .color(p.ink_soft),
                        );
                        ui.horizontal(|ui| {
                            for lang_opt in [AppLang::En, AppLang::Id] {
                                let selected = draft.lang == lang_opt;
                                let bg = if selected { p.accent } else { p.tile_alt };
                                let fg = if selected { p.accent_ink } else { p.ink };

                                let resp = tile_button(ui, bg, 11, 6, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        tabler_icon(ui, "world", 14.0, fg);
                                        ui.label(
                                            RichText::new(lang_opt.label())
                                                .size(12.5)
                                                .strong()
                                                .color(fg),
                                        );
                                    });
                                });
                                if resp.clicked() && !selected {
                                    draft.lang = lang_opt;
                                    audio::play(audio::Cue::ButtonClick, draft.sound_enabled);
                                }
                            }
                        });

                        // 3. UI Sound Effects (staged until Save & Apply)
                        let lbl_sound_effects =
                            tr_cfg("UI Sound Effects", "Efek Suara Antarmuka");
                        if board_checkbox(ui, &p, &mut draft.sound_enabled, lbl_sound_effects)
                            && draft.sound_enabled
                        {
                            audio::play(audio::Cue::ButtonClick, true);
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(tr_cfg(
                                    "Soft synthesized tones for clicks, server start and stop, copy, and errors.",
                                    "Nada sintetis lembut untuk klik, server mulai dan berhenti, salin, dan galat.",
                                ))
                                .size(10.5)
                                .color(p.ink_muted),
                            )
                            .wrap(),
                        );

                        // 4. Shared Folders (first entry is the primary mount)
                        ui.label(
                            RichText::new(tr_cfg("Shared Folders", "Folder Dibagikan"))
                                .size(12.0)
                                .strong()
                                .color(p.ink_soft),
                        );
                        if draft.mount_paths.is_empty() {
                            draft.mount_paths.push(String::new());
                        }
                        let lbl_browse = tr_cfg("Browse", "Pilih");
                        let mut remove_index: Option<usize> = None;
                        for index in 0..draft.mount_paths.len() {
                            ui.horizontal(|ui| {
                                board_text_input(
                                    ui,
                                    &p,
                                    &mut draft.mount_paths[index],
                                    226.0,
                                    false,
                                    "",
                                );
                                let browse_resp = tile_button(ui, p.tile_alt, 10, 5, |ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    tabler_icon(ui, "folder", 14.0, p.accent);
                                    ui.label(
                                        RichText::new(lbl_browse)
                                            .size(12.5)
                                            .strong()
                                            .color(p.ink),
                                    );
                                });
                                if browse_resp.clicked() {
                                    if let Some(picked) = rfd::FileDialog::new().pick_folder() {
                                        draft.mount_paths[index] = picked.display().to_string();
                                    }
                                }
                                if index > 0 {
                                    let remove_resp = tile_button(ui, p.tile_alt, 8, 5, |ui| {
                                        tabler_icon(ui, "x", 13.0, p.ink_soft);
                                    });
                                    if remove_resp.clicked() {
                                        remove_index = Some(index);
                                    }
                                }
                            });
                        }
                        if let Some(index) = remove_index {
                            draft.mount_paths.remove(index);
                        }
                        let lbl_add = tr_cfg("Add Folder...", "Tambah Folder...");
                        let add_resp = tile_button(ui, p.tile_alt, 10, 5, |ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            tabler_icon(ui, "folder-plus", 14.0, p.accent);
                            ui.label(
                                RichText::new(lbl_add)
                                    .size(12.5)
                                    .strong()
                                    .color(p.ink),
                            );
                        });
                        if add_resp.clicked() {
                            if let Some(picked) = rfd::FileDialog::new().pick_folder() {
                                draft.mount_paths.push(picked.display().to_string());
                            }
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(tr_cfg(
                                    "Each folder appears as a top-level folder on the web board.",
                                    "Setiap folder tampil sebagai folder tingkat atas di papan web.",
                                ))
                                .size(10.5)
                                .color(p.ink_muted),
                            )
                            .wrap(),
                        );

                        // 5. Network Adapter, Port, Password & Trusted Root CA
                        ui.label(
                            RichText::new(tr_cfg("Network & Security", "Jaringan & Keamanan"))
                                .size(12.0)
                                .strong()
                                .color(p.ink_soft),
                        );

                        // Network Interface / Adapter Selector (Auto + all active IPv4 adapters)
                        let interfaces = list_network_interfaces();
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                            let auto_selected = draft.bind_ip.is_none();
                            let auto_bg = if auto_selected { p.accent } else { p.tile_alt };
                            let auto_fg = if auto_selected { p.accent_ink } else { p.ink };
                            let auto_resp = tile_button(ui, auto_bg, 8, 4, |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                tabler_icon(ui, "wifi", 12.0, auto_fg);
                                ui.label(
                                    RichText::new(tr_cfg("Auto IP", "IP Otomatis"))
                                        .size(11.0)
                                        .strong()
                                        .color(auto_fg),
                                );
                            });
                            if auto_resp.clicked() && !auto_selected {
                                draft.bind_ip = None;
                            }

                            for iface in interfaces.iter().take(4) {
                                let is_sel = draft.bind_ip.as_deref() == Some(iface.ip.as_str());
                                let bg = if is_sel { p.accent } else { p.tile_alt };
                                let fg = if is_sel { p.accent_ink } else { p.ink };
                                let pill_label = format!("{} ({})", iface.ip, iface.name);
                                let i_resp = tile_button(ui, bg, 8, 4, |ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    tabler_icon(ui, interface_icon_name(&iface.kind), 11.0, fg);
                                    ui.label(
                                        RichText::new(pill_label)
                                            .size(10.5)
                                            .strong()
                                            .color(fg),
                                    );
                                })
                                .on_hover_text(&iface.kind_label);
                                if i_resp.clicked() && !is_sel {
                                    draft.bind_ip = Some(iface.ip.clone());
                                }
                            }
                        });

                        let lbl_require_pw = tr_cfg("Require Password", "Kunci Kata Sandi");
                        let lbl_pw_hint =
                            tr_cfg("Browser access password...", "Kata sandi akses browser...");
                        let lbl_allow_del = tr_cfg(
                            "Allow browser visitors to delete files",
                            "Izinkan pengunjung browser menghapus berkas",
                        );
                        ui.horizontal(|ui| {
                            Frame::NONE
                                .inner_margin(Margin::symmetric(0, 5))
                                .show(ui, |ui| {
                                    ui.label(RichText::new("HTTP Port:").size(12.5).color(p.ink));
                                });
                            board_text_input(ui, &p, &mut draft.port_input, 76.0, false, "");
                            ui.add_space(4.0);
                            Frame::NONE
                                .inner_margin(Margin::symmetric(0, 4))
                                .show(ui, |ui| {
                                    board_checkbox(
                                        ui,
                                        &p,
                                        &mut draft.password_enabled,
                                        lbl_require_pw,
                                    );
                                });
                        });

                        if draft.password_enabled {
                            board_password_input(
                                ui,
                                &p,
                                &mut draft.password_input,
                                &mut draft.show_password,
                                320.0,
                                lbl_pw_hint,
                            );
                        }

                        // Persistent Local Root CA Trust Downloads (.crt & iOS/macOS .mobileconfig)
                        if let Some(port) = active_port {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let crt_url = format!("https://{}:{}/api/ca.crt", lan_ip, port);
                                let crt_resp = tile_button(ui, p.tile_alt, 9, 4, |ui| {
                                    ui.spacing_mut().item_spacing.x = 4.5;
                                    tabler_icon(ui, "download", 12.5, p.accent);
                                    ui.label(
                                        RichText::new(tr_cfg("Root CA (.crt)", "Root CA (.crt)"))
                                            .size(11.0)
                                            .strong()
                                            .color(p.ink),
                                    );
                                })
                                .on_hover_text(tr_cfg(
                                    "Download xshared Local Root CA certificate for Windows, Android, or Linux",
                                    "Unduh sertifikat Root CA Lokal xshared untuk Windows, Android, atau Linux",
                                ));
                                if crt_resp.clicked() {
                                    open_external_url(&crt_url);
                                }

                                let mc_url =
                                    format!("https://{}:{}/api/ca.mobileconfig", lan_ip, port);
                                let mc_resp = tile_button(ui, p.tile_alt, 9, 4, |ui| {
                                    ui.spacing_mut().item_spacing.x = 4.5;
                                    tabler_icon(ui, "download", 12.5, p.accent);
                                    ui.label(
                                        RichText::new(tr_cfg(
                                            "iOS / macOS Profile",
                                            "Profil iOS / macOS",
                                        ))
                                        .size(11.0)
                                        .strong()
                                        .color(p.ink),
                                    );
                                })
                                .on_hover_text(tr_cfg(
                                    "Download Apple .mobileconfig trust profile for iPhone, iPad, or macOS",
                                    "Unduh profil kepercayaan .mobileconfig Apple untuk iPhone, iPad, atau macOS",
                                ));
                                if mc_resp.clicked() {
                                    open_external_url(&mc_url);
                                }
                            });
                        }

                        // Access Mode Presets: Read/Write, Read-Only, Drop-Box
                        ui.label(
                            RichText::new(tr_cfg("Visitor Access Mode", "Mode Akses Pengunjung"))
                                .size(12.0)
                                .strong()
                                .color(p.ink_soft),
                        );
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            let presets = [
                                (
                                    AccessMode::ReadWrite,
                                    "folder-open",
                                    tr_cfg("Read/Write", "Baca/Tulis"),
                                ),
                                (
                                    AccessMode::ReadOnly,
                                    "eye",
                                    tr_cfg("Read-Only", "Hanya Baca"),
                                ),
                                (
                                    AccessMode::DropBox,
                                    "cloud-upload",
                                    tr_cfg("Drop-Box", "Kotak Masuk"),
                                ),
                            ];
                            for (mode_opt, icon_name, label) in presets {
                                let selected = draft.access_mode == mode_opt;
                                let bg = if selected { p.accent } else { p.tile_alt };
                                let fg = if selected { p.accent_ink } else { p.ink };
                                let m_resp = tile_button(ui, bg, 9, 5, |ui| {
                                    ui.spacing_mut().item_spacing.x = 4.5;
                                    tabler_icon(ui, icon_name, 13.5, fg);
                                    ui.label(
                                        RichText::new(label).size(11.5).strong().color(fg),
                                    );
                                });
                                if m_resp.clicked() && !selected {
                                    draft.access_mode = mode_opt;
                                    audio::play(audio::Cue::ButtonClick, draft.sound_enabled);
                                }
                            }
                        });

                        if draft.access_mode == AccessMode::ReadWrite {
                            board_checkbox(ui, &p, &mut draft.allow_delete, lbl_allow_del);
                        }

                        // 6. Bandwidth Speed Limit (Checkbox + Custom Input + KB/s or MB/s, no preset buttons)
                        let lbl_speed_limit = tr_cfg(
                            "Limit transfer speed (Upload & Download)",
                            "Batasi kecepatan transfer (Unggah & Unduh)",
                        );
                        board_checkbox(ui, &p, &mut draft.speed_limit_enabled, lbl_speed_limit);

                        if draft.speed_limit_enabled {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                Frame::NONE
                                    .inner_margin(Margin::symmetric(0, 1))
                                    .show(ui, |ui| {
                                        tabler_icon(ui, "gauge", 16.0, p.accent);
                                    });
                                board_text_input_sized(
                                    ui,
                                    &p,
                                    &mut draft.speed_limit_input,
                                    72.0,
                                    2,
                                    13.0,
                                    11.5,
                                    false,
                                    "",
                                );

                                for unit_opt in [SpeedUnit::Kbps, SpeedUnit::Mbps] {
                                    let selected = draft.speed_limit_unit == unit_opt;
                                    let bg = if selected { p.accent } else { p.tile_alt };
                                    let fg = if selected { p.accent_ink } else { p.ink };
                                    let u_resp = tile_button(ui, bg, 8, 2, |ui| {
                                        ui.label(
                                            RichText::new(unit_opt.label())
                                                .size(11.0)
                                                .strong()
                                                .color(fg),
                                        );
                                    });
                                    if u_resp.clicked() && !selected {
                                        draft.speed_limit_unit = unit_opt;
                                    }
                                }
                            });
                        }

                        // 7. DLNA Media Server (plain HTTP for TVs, VLC, Infuse)
                        let lbl_dlna = tr_cfg(
                            "Enable DLNA media server (VLC, Infuse, Smart TVs)",
                            "Aktifkan server media DLNA (VLC, Infuse, Smart TV)",
                        );
                        board_checkbox(ui, &p, &mut draft.dlna_enabled, lbl_dlna);

                        if draft.dlna_enabled {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                Frame::NONE
                                    .inner_margin(Margin::symmetric(0, 1))
                                    .show(ui, |ui| {
                                        tabler_icon(ui, "server", 16.0, p.accent);
                                    });
                                board_text_input_sized(
                                    ui,
                                    &p,
                                    &mut draft.dlna_port_input,
                                    72.0,
                                    2,
                                    13.0,
                                    11.5,
                                    false,
                                    "8200",
                                );
                                ui.label(
                                    RichText::new(tr_cfg("DLNA HTTP port", "Port HTTP DLNA"))
                                        .size(11.0)
                                        .color(p.ink_soft),
                                );
                            });
                        }

                        // 8. One-Click Public Tunnel (Cloudflare / ngrok / Pinggy SSH)
                        let lbl_tunnel = tr_cfg(
                            "Enable public HTTPS tunnel (external access)",
                            "Aktifkan terowongan publik HTTPS (akses luar)",
                        );
                        board_checkbox(ui, &p, &mut draft.tunnel_enabled, lbl_tunnel);

                        if draft.tunnel_enabled {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                for prov_opt in [
                                    TunnelProvider::Cloudflared,
                                    TunnelProvider::Ngrok,
                                    TunnelProvider::Pinggy,
                                ] {
                                    let selected = draft.tunnel_provider == prov_opt;
                                    let bg = if selected { p.accent } else { p.tile_alt };
                                    let fg = if selected { p.accent_ink } else { p.ink };
                                    let p_resp = tile_button(ui, bg, 9, 4, |ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        tabler_icon(ui, "world", 12.5, fg);
                                        ui.label(
                                            RichText::new(prov_opt.short_label())
                                                .size(11.0)
                                                .strong()
                                                .color(fg),
                                        );
                                    });
                                    if p_resp.clicked() && !selected {
                                        draft.tunnel_provider = prov_opt;
                                    }
                                }
                            });

                            if draft.tunnel_provider == TunnelProvider::Ngrok {
                                let token_hint = tr_cfg(
                                    "Optional ngrok authtoken...",
                                    "Authtoken ngrok opsional...",
                                );
                                board_text_input_sized(
                                    ui,
                                    &p,
                                    &mut draft.ngrok_authtoken,
                                    320.0,
                                    3,
                                    13.0,
                                    11.5,
                                    true,
                                    token_hint,
                                );
                            }

                            let bin_name = draft.tunnel_provider.binary_name();
                            if find_binary_in_path(bin_name).is_none() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(draft.tunnel_provider.install_hint(is_id_ui))
                                            .size(10.5)
                                            .color(p.status_err),
                                    )
                                    .wrap(),
                                );
                            }
                        }
                                });
                        });
                },
            );
            if apply_pending_draft {
                self.apply_config_draft(draft);
                self.show_config_modal = false;
                self.config_draft = None;
            } else if !keep_open {
                self.show_config_modal = false;
                self.config_draft = None;
            } else {
                self.config_draft = Some(draft);
            }
        }

        // MODAL 2: ABOUT MODAL (Minimalist: No Protocol/Theme box, No Close button, GitHub icon linking to https://github.com/mrbvrz/xshared)
        if ready_to_render_modals && self.show_about_modal {
            let modal_t = animate_spring_f32(
                ctx,
                egui::Id::new("about_modal_spring"),
                1.0,
                28.0,
                0.82,
                Some(0.0),
            );
            let modal_scale = (0.96 + 0.04 * modal_t).clamp(0.92, 1.03);
            let modal_opacity = modal_t.clamp(0.0, 1.0);
            let card_w = (340.0 * modal_scale).round();
            let pad_x = (20.0 * modal_scale).round() as i8;
            let pad_y = (18.0 * modal_scale).round() as i8;

            let modal_resp = egui::Modal::new(egui::Id::new("xshared_about_modal"))
                .backdrop_color(Color32::TRANSPARENT)
                .show(ctx, |ui| {
                    ui.set_opacity(modal_opacity);
                    ui.set_width(card_w);
                    dialog_frame(p.tile, pad_x, pad_y).show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 12.0);

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            ui.add(
                                egui::Image::from_texture(&self.app_icon_tex)
                                    .fit_to_exact_size(Vec2::splat(38.0))
                                    .corner_radius(CornerRadius::same(10)),
                            );
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new("xshared")
                                        .size(19.0)
                                        .strong()
                                        .color(p.ink),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "v{} · {}",
                                        env!("CARGO_PKG_VERSION"),
                                        self.tr(
                                            "Portable HTTPS LAN File Board",
                                            "Papan Berkas HTTPS LAN Portabel"
                                        )
                                    ))
                                    .size(12.0)
                                    .color(p.accent),
                                );
                            });
                        });

                        ui.add(
                            egui::Label::new(
                                RichText::new(self.tr(
                                    "Share any local folder across your Wi-Fi or LAN over encrypted HTTPS with zero installation. Includes multi-file upload, instant ZIP download, and QR code access.",
                                    "Bagikan folder lokal melalui Wi-Fi atau jaringan LAN lewat koneksi terenkripsi HTTPS tanpa instalasi. Mendukung unggah banyak berkas, unduh ZIP instan, dan akses kode QR.",
                                ))
                                .size(13.0)
                                .color(p.ink_soft),
                            )
                            .wrap(),
                        );

                        // GitHub Icon Link to https://github.com/mrbvrz/xshared
                        ui.horizontal(|ui| {
                            let gh_resp = tile_button(ui, p.tile_alt, 12, 8, |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                tabler_icon(ui, "brand-github", 18.0, p.ink);
                                ui.label(
                                    RichText::new("github.com/mrbvrz/xshared")
                                        .size(13.0)
                                        .strong()
                                        .color(p.ink),
                                );
                            })
                            .on_hover_text("https://github.com/mrbvrz/xshared");
                            if gh_resp.clicked() {
                                open_external_url("https://github.com/mrbvrz/xshared");
                            }
                        });
                    });
                });
            if modal_resp.should_close() {
                self.show_about_modal = false;
            }
        }

        // MODAL 3: QUIT CONFIRMATION MODAL (Triggered when server is active and user clicks Close / Quit)
        if ready_to_render_modals && self.show_quit_modal {
            let modal_t = animate_spring_f32(
                ctx,
                egui::Id::new("quit_modal_spring"),
                1.0,
                28.0,
                0.82,
                Some(0.0),
            );
            let modal_scale = (0.96 + 0.04 * modal_t).clamp(0.92, 1.03);
            let modal_opacity = modal_t.clamp(0.0, 1.0);
            let card_w = (340.0 * modal_scale).round();
            let pad_x = (20.0 * modal_scale).round() as i8;
            let pad_y = (18.0 * modal_scale).round() as i8;

            let modal_resp = egui::Modal::new(egui::Id::new("xshared_quit_modal"))
                .backdrop_color(Color32::TRANSPARENT)
                .show(ctx, |ui| {
                    ui.set_opacity(modal_opacity);
                    ui.set_width(card_w);
                    dialog_frame(p.tile, pad_x, pad_y).show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 12.0);

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            tabler_icon(ui, "alert-circle", 22.0, p.status_err);
                            ui.label(
                                RichText::new(self.tr(
                                    "Server Still Running",
                                    "Server Masih Berjalan",
                                ))
                                .size(17.0)
                                .strong()
                                .color(p.ink),
                            );
                        });

                        ui.add(
                            egui::Label::new(
                                RichText::new(self.tr(
                                    "The HTTPS file sharing server is currently active. Quitting xshared will immediately stop file sharing and disconnect active transfers.",
                                    "Server berbagi berkas HTTPS sedang aktif. Keluar dari xshared akan langsung menghentikan layanan berbagi berkas dan memutus transfer aktif.",
                                ))
                                .size(13.0)
                                .color(p.ink_soft),
                            )
                            .wrap(),
                        );

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            let cancel_lbl = self.tr("Cancel", "Batal");
                            let cancel_resp = tile_button(ui, p.tile_alt, 14, 8, |ui| {
                                ui.label(
                                    RichText::new(cancel_lbl)
                                        .size(13.0)
                                        .strong()
                                        .color(p.ink),
                                );
                            });
                            if cancel_resp.clicked() {
                                self.show_quit_modal = false;
                            }

                            let quit_lbl = self.tr("Stop & Quit", "Hentikan & Keluar");
                            let stop_red = Color32::from_rgb(185, 28, 28);
                            let quit_resp = tile_button(ui, stop_red, 14, 8, |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                tabler_icon(ui, "player-stop", 14.0, Color32::WHITE);
                                ui.label(
                                    RichText::new(quit_lbl)
                                        .size(13.0)
                                        .strong()
                                        .color(Color32::WHITE),
                                );
                            });
                            if quit_resp.clicked() {
                                self.stop_server_silent();
                                self.allow_immediate_quit = true;
                                self.show_quit_modal = false;
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        });
                    });
                });
            if modal_resp.should_close() {
                self.show_quit_modal = false;
            }
        }

        // MODAL 4: LAN SCRATCHPAD & BIDIRECTIONAL CLIPBOARD MODAL
        if ready_to_render_modals && self.show_clipboard_modal {
            let modal_t = animate_spring_f32(
                ctx,
                egui::Id::new("clipboard_modal_spring"),
                1.0,
                28.0,
                0.82,
                Some(0.0),
            );
            let modal_scale = (0.96 + 0.04 * modal_t).clamp(0.92, 1.03);
            let modal_opacity = modal_t.clamp(0.0, 1.0);
            let card_w = (376.0 * modal_scale).round();
            let pad_x = (16.0 * modal_scale).round() as i8;
            let pad_y = (14.0 * modal_scale).round() as i8;

            let is_clip_copied = self
                .clipboard_copied_until
                .map(|until| Instant::now() < until)
                .unwrap_or(false);
            if is_clip_copied {
                ctx.request_repaint_after(Duration::from_millis(80));
            }
            let (_, updated_at) = self.state.get_clipboard_snapshot();

            let modal_resp = egui::Modal::new(egui::Id::new("xshared_clipboard_modal"))
                .backdrop_color(Color32::TRANSPARENT)
                .show(ctx, |ui| {
                    ui.set_opacity(modal_opacity);
                    ui.set_width(card_w);
                    dialog_frame(p.tile, pad_x, pad_y).show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 8.0);

                        ui.horizontal(|ui| {
                            tabler_icon(ui, "clipboard-text", 18.0, p.accent);
                            ui.label(
                                RichText::new(self.tr("LAN Scratchpad", "Papan Teks LAN"))
                                    .size(16.5)
                                    .strong()
                                    .color(p.ink),
                            );

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let close_resp = tile_button(ui, p.tile_alt, 8, 5, |ui| {
                                    tabler_icon(ui, "x", 14.0, p.ink);
                                });
                                if close_resp.clicked() {
                                    self.show_clipboard_modal = false;
                                }

                                let updated_str = if updated_at.is_empty() {
                                    self.tr("Not synced yet", "Belum disinkronkan").to_string()
                                } else {
                                    format!(
                                        "{} {}",
                                        self.tr("Synced", "Sinkron"),
                                        updated_at
                                    )
                                };
                                ui.label(
                                    RichText::new(updated_str)
                                        .size(11.5)
                                        .color(p.ink_muted),
                                );
                            });
                        });

                        ui.add(
                            egui::Label::new(
                                RichText::new(self.tr(
                                    "Share text, links, or code snippets bidirectionally between this desktop and connected LAN browsers.",
                                    "Bagikan teks, tautan, atau potongan kode dua arah antara desktop ini dan peramban di jaringan LAN.",
                                ))
                                .size(12.5)
                                .color(p.ink_soft),
                            )
                            .wrap(),
                        );

                        let editor_inner = Frame::NONE
                            .fill(p.tile_alt)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(150.0)
                                    .show(ui, |ui| {
                                        let hint = self.tr(
                                            "Paste or type text, URLs, or snippets to share across your LAN...",
                                            "Tempel atau ketik teks, tautan, atau catatan untuk dibagikan ke LAN...",
                                        );
                                        ui.add(
                                            egui::TextEdit::multiline(&mut self.clipboard_input)
                                                .frame(false)
                                                .font(egui::FontId::proportional(12.5))
                                                .text_color(p.ink)
                                                .desired_rows(6)
                                                .desired_width(f32::INFINITY)
                                                .hint_text(
                                                    RichText::new(hint).size(12.0).color(p.ink_muted),
                                                ),
                                        )
                                    })
                                    .inner
                            });
                        let editor_rect = editor_inner.response.rect;
                        let editor_focused = editor_inner.inner.has_focus();
                        let stroke_c = if editor_focused {
                            p.accent
                        } else {
                            p.tile_active
                        };
                        ui.painter().rect_stroke(
                            editor_rect,
                            CornerRadius::same(10),
                            Stroke::new(if editor_focused { 1.4 } else { 1.0 }, stroke_c),
                            egui::StrokeKind::Inside,
                        );

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;

                            let copy_lbl = if is_clip_copied {
                                self.tr("Copied", "Tersalin")
                            } else {
                                self.tr("Copy", "Salin")
                            };
                            let copy_icon = if is_clip_copied { "check" } else { "copy" };
                            let copy_fg = if is_clip_copied { p.status_ok } else { p.ink };
                            let copy_resp = tile_button(ui, p.tile_alt, 10, 6, |ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                tabler_icon(ui, copy_icon, 14.0, copy_fg);
                                ui.label(
                                    RichText::new(copy_lbl)
                                        .size(12.5)
                                        .strong()
                                        .color(copy_fg),
                                );
                            });
                            if copy_resp.clicked() {
                                ctx.copy_text(self.clipboard_input.clone());
                                self.clipboard_copied_until =
                                    Some(Instant::now() + Duration::from_secs(2));
                                self.play_sound(audio::Cue::CopyLink);
                            }

                            let clear_lbl = self.tr("Clear", "Bersihkan");
                            let clear_resp = tile_button(ui, p.tile_alt, 10, 6, |ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                tabler_icon(ui, "trash", 14.0, p.ink_soft);
                                ui.label(
                                    RichText::new(clear_lbl)
                                        .size(12.5)
                                        .strong()
                                        .color(p.ink),
                                );
                            });
                            if clear_resp.clicked() {
                                self.clipboard_input.clear();
                                self.state.update_clipboard_text("");
                            }

                            let refresh_resp = tile_button(ui, p.tile_alt, 8, 6, |ui| {
                                tabler_icon(ui, "refresh", 14.0, p.ink_soft);
                            })
                            .on_hover_text(self.tr(
                                "Load latest text from LAN",
                                "Muat teks terbaru dari LAN",
                            ));
                            if refresh_resp.clicked() {
                                self.clipboard_input = self.state.get_clipboard_snapshot().0;
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let save_lbl = self.tr("Save to LAN", "Simpan ke LAN");
                                let save_resp = tile_button(ui, p.accent, 12, 6, |ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    tabler_icon(ui, "check", 14.0, p.accent_ink);
                                    ui.label(
                                        RichText::new(save_lbl)
                                            .size(12.5)
                                            .strong()
                                            .color(p.accent_ink),
                                    );
                                });
                                if save_resp.clicked() {
                                    let (saved, _) =
                                        self.state.update_clipboard_text(&self.clipboard_input);
                                    self.clipboard_input = saved;
                                }
                            });
                        });
                    });
                });
            if modal_resp.should_close() {
                self.show_clipboard_modal = false;
            }
        }

        // MODAL 5: CONNECTED DEVICES & CLIENT SESSION INSPECTOR MODAL
        if ready_to_render_modals && self.show_clients_modal {
            let modal_t = animate_spring_f32(
                ctx,
                egui::Id::new("clients_modal_spring"),
                1.0,
                28.0,
                0.82,
                Some(0.0),
            );
            let modal_scale = (0.96 + 0.04 * modal_t).clamp(0.92, 1.03);
            let modal_opacity = modal_t.clamp(0.0, 1.0);
            let card_w = (384.0 * modal_scale).round();
            let pad_x = (16.0 * modal_scale).round() as i8;
            let pad_y = (14.0 * modal_scale).round() as i8;
            let clients = self.state.snapshot_clients();

            let modal_resp = egui::Modal::new(egui::Id::new("xshared_clients_modal"))
                .backdrop_color(Color32::TRANSPARENT)
                .show(ctx, |ui| {
                    ui.set_opacity(modal_opacity);
                    ui.set_width(card_w);
                    dialog_frame(p.tile, pad_x, pad_y).show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 8.0);

                        ui.horizontal(|ui| {
                            tabler_icon(ui, "users", 18.0, p.accent);
                            ui.label(
                                RichText::new(self.tr(
                                    "Connected Devices & Sessions",
                                    "Perangkat & Sesi Terhubung",
                                ))
                                .size(16.0)
                                .strong()
                                .color(p.ink),
                            );

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let close_resp = tile_button(ui, p.tile_alt, 8, 5, |ui| {
                                    tabler_icon(ui, "x", 14.0, p.ink);
                                });
                                if close_resp.clicked() {
                                    self.show_clients_modal = false;
                                }
                            });
                        });

                        ui.add(
                            egui::Label::new(
                                RichText::new(self.tr(
                                    "Inspect active browser sessions, transfer volumes, and revoke or block individual devices.",
                                    "Tinjau sesi peramban aktif, volume transfer, dan putuskan atau blokir perangkat tertentu.",
                                ))
                                .size(12.0)
                                .color(p.ink_soft),
                            )
                            .wrap(),
                        );

                        egui::ScrollArea::vertical()
                            .max_height(240.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 6.0;
                                if clients.is_empty() {
                                    tile_frame(p.tile_alt, 12, 12).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(
                                            RichText::new(self.tr(
                                                "No client devices have connected yet.",
                                                "Belum ada perangkat klien yang terhubung.",
                                            ))
                                            .size(12.5)
                                            .color(p.ink_soft),
                                        );
                                    });
                                } else {
                                    for client in &clients {
                                        tile_frame(p.tile_alt, 12, 9).show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.spacing_mut().item_spacing.y = 4.0;

                                            ui.horizontal(|ui| {
                                                let dot_color = if client.blocked {
                                                    p.status_err
                                                } else if client.sse_active {
                                                    p.status_ok
                                                } else {
                                                    p.ink_muted
                                                };
                                                let (dot_rect, _) = ui.allocate_exact_size(
                                                    Vec2::splat(8.0),
                                                    egui::Sense::hover(),
                                                );
                                                ui.painter().circle_filled(
                                                    dot_rect.center(),
                                                    3.5,
                                                    dot_color,
                                                );
                                                tabler_icon(
                                                    ui,
                                                    os_icon_name(client.os_kind),
                                                    13.0,
                                                    p.accent,
                                                );
                                                tabler_icon(
                                                    ui,
                                                    browser_icon_name(client.browser_kind),
                                                    13.0,
                                                    p.ink_soft,
                                                );
                                                ui.label(
                                                    RichText::new(&client.device_label)
                                                        .size(13.0)
                                                        .strong()
                                                        .color(p.ink),
                                                );
                                                ui.label(
                                                    RichText::new("·")
                                                        .size(12.0)
                                                        .color(p.ink_muted),
                                                );
                                                ui.label(
                                                    RichText::new(&client.ip)
                                                        .size(12.0)
                                                        .color(p.accent),
                                                );

                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        let state_badge = if client.blocked {
                                                            self.tr("Blocked", "Diblokir")
                                                        } else if client.sse_active {
                                                            self.tr("Live", "Aktif")
                                                        } else {
                                                            self.tr("Idle", "Diam")
                                                        };
                                                        ui.label(
                                                            RichText::new(state_badge)
                                                                .size(11.0)
                                                                .strong()
                                                                .color(dot_color),
                                                        );
                                                    },
                                                );
                                            });

                                            ui.horizontal(|ui| {
                                                let meta_line = format!(
                                                    "↑ {} · ↓ {} · {}",
                                                    format_total_bytes(client.uploaded_bytes),
                                                    format_total_bytes(client.downloaded_bytes),
                                                    client.last_seen_at
                                                );
                                                ui.label(
                                                    RichText::new(meta_line)
                                                        .size(11.0)
                                                        .color(p.ink_soft),
                                                );

                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        ui.spacing_mut().item_spacing.x = 5.0;
                                                        if client.blocked {
                                                            let unblk_lbl =
                                                                self.tr("Unblock", "Buka Blokir");
                                                            let unblk_resp = tile_button(
                                                                ui,
                                                                p.tile_active,
                                                                9,
                                                                4,
                                                                |ui| {
                                                                    ui.label(
                                                                        RichText::new(unblk_lbl)
                                                                            .size(11.0)
                                                                            .strong()
                                                                            .color(p.status_ok),
                                                                    );
                                                                },
                                                            );
                                                            if unblk_resp.clicked() {
                                                                self.state
                                                                    .unblock_client_ip(&client.ip);
                                                            }
                                                        } else {
                                                            let blk_lbl =
                                                                self.tr("Block IP", "Blokir IP");
                                                            let blk_resp = tile_button(
                                                                ui,
                                                                p.tile_active,
                                                                8,
                                                                4,
                                                                |ui| {
                                                                    ui.label(
                                                                        RichText::new(blk_lbl)
                                                                            .size(11.0)
                                                                            .strong()
                                                                            .color(p.status_err),
                                                                    );
                                                                },
                                                            );
                                                            if blk_resp.clicked() {
                                                                self.state.revoke_client(
                                                                    &client.client_id,
                                                                    true,
                                                                );
                                                            }

                                                            let kick_lbl =
                                                                self.tr("Disconnect", "Putuskan");
                                                            let kick_resp = tile_button(
                                                                ui,
                                                                p.tile_active,
                                                                8,
                                                                4,
                                                                |ui| {
                                                                    ui.label(
                                                                        RichText::new(kick_lbl)
                                                                            .size(11.0)
                                                                            .strong()
                                                                            .color(p.ink),
                                                                    );
                                                                },
                                                            );
                                                            if kick_resp.clicked() {
                                                                self.state.revoke_client(
                                                                    &client.client_id,
                                                                    false,
                                                                );
                                                            }
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                    }
                                }
                            });
                    });
                });
            if modal_resp.should_close() {
                self.show_clients_modal = false;
            }
        }

        // SEPARATE NATIVE OS WINDOW: NETWORK ACTIVITY LOGS (with spring-physics entrance)
        if self.show_logs_window && !self.was_logs_open {
            self.was_logs_open = true;
            reset_spring_f32(ctx, egui::Id::new("logs_window_spring"), 0.0);
        } else if !self.show_logs_window && self.was_logs_open {
            self.was_logs_open = false;
        }
        if self.show_logs_window {
            let logs_t = animate_spring_f32(
                ctx,
                egui::Id::new("logs_window_spring"),
                1.0,
                28.0,
                0.84,
                Some(0.0),
            );
            let logs_opacity = logs_t.clamp(0.0, 1.0);
            let logs_scale = (0.96 + 0.04 * logs_t).clamp(0.94, 1.02);
            let logs_pad_x = (14.0 * logs_scale).round() as i8;
            let logs_pad_y = (12.0 * logs_scale).round() as i8;
            let logs_title = self
                .tr(
                    "xshared · Network Activity Logs",
                    "xshared · Catatan Aktivitas Jaringan",
                )
                .to_string();
            let lbl_heading = self
                .tr("Network Activity Logs", "Catatan Aktivitas Jaringan")
                .to_string();
            let lbl_clear = self.tr("Clear", "Bersihkan").to_string();
            let lbl_empty = self
                .tr(
                    "No requests recorded yet.",
                    "Belum ada permintaan tercatat.",
                )
                .to_string();
            let state_ref = self.state.clone();
            let mut keep_open = self.show_logs_window;

            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("xshared_logs_viewport"),
                egui::ViewportBuilder::default()
                    .with_title(&logs_title)
                    .with_inner_size([520.0, 380.0])
                    .with_min_inner_size([400.0, 260.0])
                    .with_transparent(true)
                    .with_fullsize_content_view(true)
                    .with_titlebar_shown(false)
                    .with_title_shown(false)
                    .with_titlebar_buttons_shown(false),
                |ctx, _class| {
                    let logs_vibrancy = apply_native_vibrancy_to_viewport_title(&logs_title, is_dark);
                    let logs_p =
                        CukupBoardPalette::from_is_dark_with_vibrancy(is_dark, logs_vibrancy);
                    apply_board_visuals(ctx, &logs_p);
                    let p = logs_p;
                    if ctx.input(|i| i.viewport().close_requested()) {
                        keep_open = false;
                    }

                    egui::TopBottomPanel::top("logs_window_top")
                        .show_separator_line(false)
                        .frame(
                            Frame::NONE
                                .fill(p.ground)
                                .inner_margin(Margin::symmetric(16, 12)),
                        )
                        .show(ctx, |ui| {
                            ui.set_opacity(logs_opacity);
                            ui.horizontal(|ui| {
                                let title_resp = ui
                                    .scope_builder(
                                        egui::UiBuilder::new().sense(egui::Sense::click_and_drag()),
                                        |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 8.0;
                                                tabler_icon(ui, "terminal", 18.0, p.accent);
                                                ui.label(
                                                    RichText::new(&lbl_heading)
                                                        .size(16.0)
                                                        .strong()
                                                        .color(p.ink),
                                                );
                                            });
                                        },
                                    )
                                    .response;
                                if title_resp.drag_started_by(egui::PointerButton::Primary) {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                                }

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        let close_resp = tile_button(ui, p.tile_alt, 8, 5, |ui| {
                                            tabler_icon(ui, "x", 14.0, p.ink);
                                        });
                                        if close_resp.hovered() {
                                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if close_resp.clicked() {
                                            keep_open = false;
                                        }

                                        let clear_resp =
                                            tile_button(ui, p.tile_alt, 10, 5, |ui| {
                                                ui.spacing_mut().item_spacing.x = 5.0;
                                                tabler_icon(ui, "trash", 14.0, p.ink_soft);
                                                ui.label(
                                                    RichText::new(&lbl_clear)
                                                        .size(12.5)
                                                        .strong()
                                                        .color(p.ink),
                                                );
                                            });
                                        if clear_resp.clicked() {
                                            if let Ok(mut logs) = state_ref.logs.write() {
                                                logs.clear();
                                            }
                                        }

                                        let rem_w = ui.available_width();
                                        if rem_w > 4.0 {
                                            let (_rect, spacer_resp) = ui.allocate_exact_size(
                                                Vec2::new(rem_w, 24.0),
                                                egui::Sense::click_and_drag(),
                                            );
                                            if spacer_resp
                                                .drag_started_by(egui::PointerButton::Primary)
                                            {
                                                ctx.send_viewport_cmd(
                                                    egui::ViewportCommand::StartDrag,
                                                );
                                            }
                                        }
                                    },
                                );
                            });
                            let rect = ui.max_rect();
                            ui.painter().hline(
                                rect.x_range(),
                                rect.bottom() + 11.0,
                                Stroke::new(1.0, p.tile_alt),
                            );
                        });

                    egui::CentralPanel::default()
                        .frame(
                            Frame::NONE
                                .fill(p.ground)
                                .inner_margin(Margin::symmetric(logs_pad_x, logs_pad_y)),
                        )
                        .show(ctx, |ui| {
                            ui.set_opacity(logs_opacity);
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.spacing_mut().item_spacing.y = 5.0;
                                    if let Ok(logs) = state_ref.logs.read() {
                                        if logs.is_empty() {
                                            tile_frame(p.tile, 14, 12).show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.label(
                                                    RichText::new(&lbl_empty)
                                                        .size(13.0)
                                                        .color(p.ink_soft),
                                                );
                                            });
                                        } else {
                                            for (idx, entry) in logs.iter().rev().enumerate() {
                                                let row_bg = if idx % 2 == 0 {
                                                    p.tile
                                                } else {
                                                    p.tile_alt
                                                };
                                                let icon_name = match entry.action.as_str() {
                                                    "UPLOAD" => "upload",
                                                    "DOWNLOAD" | "DOWNLOAD-ZIP" => "download",
                                                    "MKDIR" | "FOLDER" => "folder-plus",
                                                    "DELETE" => "trash",
                                                    "CLIPBOARD" => "clipboard-text",
                                                    "TUNNEL" => "world",
                                                    "MDNS" => "wifi",
                                                    "SESSION" => "users",
                                                    "AUTH" => "lock-open",
                                                    "AUTH-FAIL" | "ERROR" => "alert-circle",
                                                    _ => "wifi",
                                                };
                                                let action_color = match entry.action.as_str() {
                                                    "UPLOAD" | "SERVER" | "AUTH" | "TUNNEL"
                                                    | "MDNS" => p.status_ok,
                                                    "AUTH-FAIL" | "ERROR" | "DELETE" => {
                                                        p.status_err
                                                    }
                                                    _ => p.accent,
                                                };
                                                let badge_bg = Color32::from_rgba_unmultiplied(
                                                    action_color.r(),
                                                    action_color.g(),
                                                    action_color.b(),
                                                    if p.is_dark { 36 } else { 28 },
                                                );
                                                tile_frame(row_bg, 12, 8).show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.horizontal(|ui| {
                                                        ui.spacing_mut().item_spacing.x = 8.0;
                                                        tabler_icon(
                                                            ui,
                                                            icon_name,
                                                            14.5,
                                                            action_color,
                                                        );
                                                        ui.label(
                                                            RichText::new(&entry.timestamp)
                                                                .size(11.5)
                                                                .color(p.ink_muted),
                                                        );
                                                        Frame::NONE
                                                            .fill(badge_bg)
                                                            .corner_radius(CornerRadius::same(6))
                                                            .inner_margin(Margin::symmetric(6, 2))
                                                            .show(ui, |ui| {
                                                                ui.label(
                                                                    RichText::new(&entry.action)
                                                                        .size(10.5)
                                                                        .strong()
                                                                        .color(action_color),
                                                                );
                                                            });
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&entry.detail)
                                                                    .size(12.0)
                                                                    .color(p.ink),
                                                            )
                                                            .wrap(),
                                                        );
                                                    });
                                                });
                                            }
                                        }
                                    }
                                });
                        });
                },
            );
            self.show_logs_window = keep_open;
        }
    }
}

fn find_available_port(preferred: u16) -> u16 {
    for p in preferred..=preferred.saturating_add(100) {
        if std::net::TcpListener::bind(("0.0.0.0", p)).is_ok() {
            return p;
        }
    }
    preferred
}

#[derive(Clone, Debug, Default)]
struct CliOverrides {
    portable_config: bool,
    shared_dir: Option<PathBuf>,
    port: Option<u16>,
    bind_ip: Option<String>,
    access_mode: Option<AccessMode>,
    allow_delete: bool,
    speed_limit_kbps: Option<u64>,
    dlna_enabled: Option<bool>,
    dlna_port: Option<u16>,
    tunnel_provider: Option<TunnelProvider>,
    ngrok_authtoken: Option<String>,
}

fn parse_cli_config() -> (ServerConfig, bool, CliOverrides) {
    let default_dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));

    let mut config = ServerConfig {
        mounts: VirtualMount::from_paths(&[default_dir]),
        port: find_available_port(8787),
        bind_ip: None,
        password: None,
        access_mode: AccessMode::ReadWrite,
        allow_delete: false,
        speed_limit_kbps: 0,
        dlna_enabled: false,
        dlna_port: 8200,
    };
    let mut headless = false;
    let mut overrides = CliOverrides::default();
    let mut cli_mounts: Vec<PathBuf> = Vec::new();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--headless" => {
                headless = true;
            }
            "--portable-config" => {
                overrides.portable_config = true;
            }
            "--dir" => {
                if let Some(val) = args.get(i + 1) {
                    cli_mounts = vec![PathBuf::from(val)];
                    i += 1;
                }
            }
            "--mount" => {
                if let Some(val) = args.get(i + 1) {
                    let pb = PathBuf::from(val);
                    if !cli_mounts.contains(&pb) {
                        cli_mounts.push(pb);
                    }
                    i += 1;
                }
            }
            "--port" => {
                if let Some(val) = args.get(i + 1) {
                    if let Ok(p) = val.parse::<u16>() {
                        config.port = p;
                        overrides.port = Some(p);
                    }
                    i += 1;
                }
            }
            "--bind-ip" => {
                if let Some(val) = args.get(i + 1) {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
                        config.bind_ip = Some(trimmed.to_string());
                        overrides.bind_ip = Some(trimmed.to_string());
                    }
                    i += 1;
                }
            }
            "--password" => {
                if let Some(val) = args.get(i + 1) {
                    if !val.is_empty() {
                        config.password = Some(val.clone());
                    }
                    i += 1;
                }
            }
            "--allow-delete" => {
                config.allow_delete = true;
                overrides.allow_delete = true;
            }
            "--access-mode" => {
                if let Some(val) = args.get(i + 1) {
                    let mode = AccessMode::from_code(val);
                    config.access_mode = mode;
                    overrides.access_mode = Some(mode);
                    i += 1;
                }
            }
            "--read-only" => {
                config.access_mode = AccessMode::ReadOnly;
                overrides.access_mode = Some(AccessMode::ReadOnly);
            }
            "--drop-box" => {
                config.access_mode = AccessMode::DropBox;
                overrides.access_mode = Some(AccessMode::DropBox);
            }
            "--speed-limit-kbps" => {
                if let Some(val) = args.get(i + 1) {
                    if let Ok(kbps) = val.parse::<u64>() {
                        config.speed_limit_kbps = kbps;
                        overrides.speed_limit_kbps = Some(kbps);
                    }
                    i += 1;
                }
            }
            "--dlna" => {
                config.dlna_enabled = true;
                overrides.dlna_enabled = Some(true);
            }
            "--dlna-port" => {
                if let Some(val) = args.get(i + 1) {
                    if let Ok(p) = val.parse::<u16>() {
                        if (1024..=65535).contains(&p) {
                            config.dlna_port = p;
                            overrides.dlna_port = Some(p);
                        }
                    }
                    i += 1;
                }
            }
            "--tunnel" => {
                if let Some(val) = args.get(i + 1) {
                    if !val.starts_with("--") {
                        overrides.tunnel_provider = Some(TunnelProvider::from_code(val));
                        i += 1;
                    } else {
                        overrides.tunnel_provider = Some(TunnelProvider::Cloudflared);
                    }
                } else {
                    overrides.tunnel_provider = Some(TunnelProvider::Cloudflared);
                }
            }
            "--ngrok-authtoken" => {
                if let Some(val) = args.get(i + 1) {
                    if !val.trim().is_empty() {
                        overrides.ngrok_authtoken = Some(val.trim().to_string());
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    if !cli_mounts.is_empty() {
        config.mounts = VirtualMount::from_paths(&cli_mounts);
        overrides.shared_dir = cli_mounts.first().cloned();
    }

    (config, headless, overrides)
}

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--audio-probe") {
        let available = audio::probe(Duration::from_millis(4500));
        println!(
            "xshared audio probe: output stream {}",
            if available {
                "ready"
            } else {
                "unavailable (no output device or unsupported platform)"
            }
        );
        if available {
            let before = audio::non_silent_samples();
            audio::play(audio::Cue::ServerStarted, true);
            std::thread::sleep(Duration::from_millis(1100));
            let played = audio::non_silent_samples().saturating_sub(before);
            println!(
                "xshared audio probe: start chime queued, {} non-silent samples mixed",
                played
            );
        }
        return Ok(());
    }
    if std::env::args().any(|a| a == "--generate-icons") {
        generate_icon_assets().expect("Failed to generate application icon assets");
        return Ok(());
    }
    let (mut config, headless, cli_overrides) = parse_cli_config();

    if headless {
        if let Some(cfg_path) = resolve_config_file_path(cli_overrides.portable_config) {
            if let Some(p_cfg) = load_persisted_config(&cfg_path) {
                if cli_overrides.shared_dir.is_none() {
                    let paths = persisted_mount_paths(&p_cfg);
                    if !paths.is_empty() {
                        config.mounts = VirtualMount::from_paths(&paths);
                    }
                }
                if cli_overrides.port.is_none() && (1024..=65535).contains(&p_cfg.port) {
                    config.port = find_available_port(p_cfg.port);
                }
                if cli_overrides.access_mode.is_none() {
                    config.access_mode = AccessMode::from_code(&p_cfg.access_mode);
                }
                if !cli_overrides.allow_delete {
                    config.allow_delete = p_cfg.allow_delete;
                }
                if cli_overrides.speed_limit_kbps.is_none() {
                    config.speed_limit_kbps = p_cfg.speed_limit_kbps;
                }
                if cli_overrides.bind_ip.is_none() {
                    config.bind_ip = p_cfg.bind_ip;
                }
                if cli_overrides.dlna_enabled.is_none() {
                    config.dlna_enabled = p_cfg.dlna_enabled;
                }
                if cli_overrides.dlna_port.is_none() && (1024..=65535).contains(&p_cfg.dlna_port)
                {
                    config.dlna_port = p_cfg.dlna_port;
                }
            }
        }
    }

    let port = config.port;
    let state = SharedServerState::new(config);
    let rt = Arc::new(Runtime::new().expect("Failed to initialize Tokio runtime"));

    if headless {
        let lan_ip = state.advertised_ip();
        let (dlna_enabled, dlna_port) = state
            .config
            .read()
            .map(|cfg| {
                (
                    cfg.dlna_enabled && cfg.access_mode != AccessMode::DropBox,
                    cfg.dlna_port,
                )
            })
            .unwrap_or((false, 8200));
        println!("xshared running in headless HTTPS mode:");
        println!("  Localhost : https://127.0.0.1:{}", port);
        println!("  LAN URL   : https://{}:{}", lan_ip, port);
        println!("  mDNS URL  : https://xshared.local:{}", port);
        if dlna_enabled {
            println!(
                "  DLNA URL  : http://{}:{}/dlna/device.xml",
                lan_ip, dlna_port
            );
        }

        let tunnel_prov = cli_overrides.tunnel_provider;
        let ngrok_token = cli_overrides.ngrok_authtoken.clone();
        rt.block_on(async move {
            if let Some(prov) = tunnel_prov {
                let (_t_tx, t_rx) = oneshot::channel::<()>();
                let state_for_tunnel = state.clone();
                tokio::spawn(async move {
                    run_public_tunnel(prov, port, ngrok_token, state_for_tunnel, t_rx).await;
                });
            }
            // Keep the sender alive for the whole headless run, otherwise the
            // graceful shutdown future fires immediately.
            let (_dlna_stop_tx, dlna_rx) = oneshot::channel::<()>();
            let _dlna_ssdp = if dlna_enabled {
                let dlna_state = state.clone();
                tokio::spawn(async move {
                    if let Err(e) =
                        dlna::run_http_server(dlna_state.clone(), dlna_port, dlna_rx).await
                    {
                        dlna_state.push_log("DLNA", e);
                    }
                });
                dlna::spawn_ssdp(state.clone())
            } else {
                None
            };
            let (_tx, rx) = oneshot::channel::<()>();
            if let Err(e) = run_http_server(state, port, rx).await {
                eprintln!("Server error: {}", e);
            }
        });
        return Ok(());
    }

    let icon_rgba = icon::render_mac_app_icon_rgba(256);
    let app_icon = egui::IconData {
        rgba: icon_rgba,
        width: 256,
        height: 256,
    };

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([450.0, 482.0])
            .with_min_inner_size([450.0, 482.0])
            .with_max_inner_size([450.0, 482.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_transparent(true)
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            .with_titlebar_buttons_shown(false)
            .with_icon(Arc::new(app_icon))
            .with_title("xshared"),
        ..Default::default()
    };

    eframe::run_native(
        "xshared",
        native_options,
        Box::new(move |cc| Ok(Box::new(XSharedApp::new(cc, rt, state, cli_overrides)))),
    )
}

fn generate_icon_assets() -> Result<(), String> {
    let icons_dir = PathBuf::from("assets/icons");
    std::fs::create_dir_all(&icons_dir).map_err(|e| e.to_string())?;

    let svg_path = icons_dir.join("app-icon.svg");
    std::fs::write(&svg_path, icon::render_mac_app_icon_svg()).map_err(|e| e.to_string())?;

    let png_512 = icon::render_mac_app_icon_png(512);
    std::fs::write(icons_dir.join("app-icon.png"), &png_512).map_err(|e| e.to_string())?;

    let png_1024 = icon::render_mac_app_icon_png(1024);
    std::fs::write(icons_dir.join("app-icon@2x.png"), &png_1024).map_err(|e| e.to_string())?;

    let ico_bytes = icon::render_windows_ico();
    std::fs::write(icons_dir.join("app-icon.ico"), &ico_bytes).map_err(|e| e.to_string())?;

    let icns_bytes = icon::render_apple_icns();
    std::fs::write(icons_dir.join("app-icon.icns"), &icns_bytes).map_err(|e| e.to_string())?;

    println!("Generated cross-platform icon assets (.svg, .png, .icns, .ico) in assets/icons/");
    Ok(())
}
