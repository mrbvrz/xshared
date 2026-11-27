#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod icon;
mod server;
mod tabler;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Frame, Margin, RichText,
    Stroke, Vec2,
};
use server::{detect_lan_ip, render_qr_svg, run_http_server, ServerConfig, SharedServerState};
use tabler::tabler_icon;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;

const UNCUT_TTF: &[u8] = include_bytes!("../assets/fonts/UncutSans-Variable.ttf");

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
    status_ok: Color32,
    status_err: Color32,
}

impl CukupBoardPalette {
    // Dark uses Cukup Kopi tone steps; Light uses Cukup Terang tone steps.
    fn from_is_dark(is_dark: bool) -> Self {
        if is_dark {
            Self {
                is_dark: true,
                ground: Color32::from_rgb(0x16, 0x14, 0x13),
                tile: Color32::from_rgb(0x1F, 0x1C, 0x1A),
                tile_alt: Color32::from_rgb(0x28, 0x24, 0x21),
                tile_active: Color32::from_rgb(0x34, 0x2E, 0x2A),
                ink: Color32::from_rgb(0xEC, 0xE5, 0xDD),
                ink_soft: Color32::from_rgb(0xC9, 0xBF, 0xB5),
                ink_muted: Color32::from_rgb(0x9E, 0x94, 0x89),
                accent: Color32::from_rgb(0xE8, 0x7D, 0x4B),
                accent_ink: Color32::from_rgb(0x16, 0x14, 0x13),
                status_ok: Color32::from_rgb(0x7D, 0xAE, 0x72),
                status_err: Color32::from_rgb(0xE0, 0x77, 0x70),
            }
        } else {
            Self {
                is_dark: false,
                ground: Color32::from_rgb(0xFA, 0xF8, 0xF5),
                tile: Color32::from_rgb(0xEF, 0xEC, 0xE6),
                tile_alt: Color32::from_rgb(0xE5, 0xE0, 0xD6),
                tile_active: Color32::from_rgb(0xDA, 0xD3, 0xC6),
                ink: Color32::from_rgb(0x22, 0x1E, 0x1B),
                ink_soft: Color32::from_rgb(0x4F, 0x48, 0x40),
                ink_muted: Color32::from_rgb(0x66, 0x5E, 0x55),
                accent: Color32::from_rgb(0xB0, 0x4F, 0x12),
                accent_ink: Color32::from_rgb(0xFA, 0xF8, 0xF5),
                status_ok: Color32::from_rgb(0x1F, 0x61, 0x2E),
                status_err: Color32::from_rgb(0x9E, 0x2A, 0x31),
            }
        }
    }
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
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(12);

    visuals.widgets.inactive.bg_fill = p.tile_alt;
    visuals.widgets.inactive.weak_bg_fill = p.tile_alt;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.5, p.ink);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(12);

    visuals.widgets.hovered.bg_fill = p.tile_active;
    visuals.widgets.hovered.weak_bg_fill = p.tile_active;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.5, p.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, p.ink);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(12);

    visuals.widgets.active.bg_fill = p.accent;
    visuals.widgets.active.weak_bg_fill = p.accent;
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals.widgets.active.fg_stroke = Stroke::new(1.5, p.accent_ink);
    visuals.widgets.active.corner_radius = CornerRadius::same(12);

    visuals.selection.bg_fill = p.accent;
    visuals.selection.stroke = Stroke::new(1.5, p.accent_ink);

    ctx.set_visuals(visuals);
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

struct XSharedDesktopApp {
    rt: Arc<Runtime>,
    state: Arc<SharedServerState>,
    app_icon_tex: egui::TextureHandle,
    lang: AppLang,
    mode: ColorMode,
    show_config_modal: bool,
    show_logs_modal: bool,
    show_qr_expand: bool,
    folder_input: String,
    port_input: String,
    password_enabled: bool,
    password_input: String,
    show_password: bool,
    allow_delete: bool,
    lan_ip: String,
    active_port: Option<u16>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    status_error: Option<String>,
    copied_notice: Option<String>,
}

impl XSharedDesktopApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        rt: Arc<Runtime>,
        initial_state: Arc<SharedServerState>,
    ) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        setup_uncut_sans(&cc.egui_ctx);
        let mode = ColorMode::System;
        let is_dark = mode.resolve_is_dark(&cc.egui_ctx);
        let palette = CukupBoardPalette::from_is_dark(is_dark);
        apply_board_visuals(&cc.egui_ctx, &palette);

        let (shared_dir, port, password, allow_delete) = {
            let cfg = initial_state.config.read().unwrap();
            (
                cfg.shared_dir.display().to_string(),
                cfg.port,
                cfg.password.clone().unwrap_or_default(),
                cfg.allow_delete,
            )
        };

        let icon_rgba = icon::render_mac_app_icon_rgba(128);
        let color_image = egui::ColorImage::from_rgba_unmultiplied([128, 128], &icon_rgba);
        let app_icon_tex = cc.egui_ctx.load_texture(
            "xshared_original_app_icon",
            color_image,
            egui::TextureOptions::LINEAR,
        );

        let mut app = Self {
            rt,
            state: initial_state,
            app_icon_tex,
            lang: AppLang::En, // English default per user requirement
            mode,
            show_config_modal: false,
            show_logs_modal: false,
            show_qr_expand: false,
            folder_input: shared_dir,
            port_input: port.to_string(),
            password_enabled: !password.is_empty(),
            password_input: password,
            show_password: false,
            allow_delete,
            lan_ip: detect_lan_ip(),
            active_port: None,
            shutdown_tx: None,
            status_error: None,
            copied_notice: None,
        };
        app.start_server();
        app
    }

    fn tr<'a>(&self, en: &'a str, id: &'a str) -> &'a str {
        match self.lang {
            AppLang::En => en,
            AppLang::Id => id,
        }
    }

    fn sync_config_to_server(&mut self) -> Result<u16, String> {
        let path = PathBuf::from(self.folder_input.trim());
        if !path.exists() || !path.is_dir() {
            return Err(self
                .tr(
                    "Selected folder does not exist or is not a directory.",
                    "Folder yang dipilih tidak ditemukan atau bukan direktori.",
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

        let pw = if self.password_enabled && !self.password_input.trim().is_empty() {
            Some(self.password_input.trim().to_string())
        } else {
            None
        };

        if let Ok(mut cfg) = self.state.config.write() {
            cfg.shared_dir = path;
            cfg.port = port;
            cfg.password = pw;
            cfg.allow_delete = self.allow_delete;
        }
        if let Ok(mut sessions) = self.state.sessions.write() {
            sessions.clear();
        }
        Ok(port)
    }

    fn start_server(&mut self) {
        self.stop_server();
        self.lan_ip = detect_lan_ip();

        let port = match self.sync_config_to_server() {
            Ok(p) => p,
            Err(msg) => {
                self.status_error = Some(msg);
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
        self.status_error = None;
    }

    fn stop_server(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
            self.state.push_log("SERVER", "HTTP server stopped");
        }
        self.active_port = None;
    }
}

impl eframe::App for XSharedDesktopApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(500));
        let is_dark = self.mode.resolve_is_dark(ctx);
        let p = CukupBoardPalette::from_is_dark(is_dark);
        apply_board_visuals(ctx, &p);

        let traffic = self.state.sample_traffic();

        // MODERN MAC-STYLE ROUNDED WINDOW SHELL (20px outer window border radius + app-colored title bar)
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(Color32::TRANSPARENT))
            .show(ctx, |ui| {
                let full_h = ui.available_height();
                let full_w = ui.available_width();
                Frame::NONE
                    .fill(p.ground)
                    .corner_radius(CornerRadius::same(20))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_min_size(Vec2::new(full_w - 24.0, full_h - 16.0));
                        let avail_w = ui.available_width();

                        // 1. Custom App-Colored Title Bar (Draggable) with Original App Icon
                        let tb_resp = ui
                            .horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 7.0;
                                ui.add(
                                    egui::Image::from_texture(&self.app_icon_tex)
                                        .fit_to_exact_size(Vec2::splat(22.0))
                                        .corner_radius(CornerRadius::same(5)),
                                );
                                ui.label(
                                    RichText::new("xshared")
                                        .size(15.5)
                                        .strong()
                                        .color(p.ink),
                                );

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;

                                        // Close Window Button
                                        let close_resp = tile_frame(p.tile_alt, 7, 5)
                                            .show(ui, |ui| {
                                                tabler_icon(ui, "x", 14.0, p.ink);
                                            })
                                            .response
                                            .interact(egui::Sense::click());
                                        if close_resp.hovered() {
                                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if close_resp.clicked() {
                                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                        }

                                        // Minimize Window Button
                                        let min_resp = tile_frame(p.tile_alt, 7, 5)
                                            .show(ui, |ui| {
                                                tabler_icon(ui, "chevron-right", 14.0, p.ink_soft);
                                            })
                                            .response
                                            .interact(egui::Sense::click());
                                        if min_resp.hovered() {
                                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if min_resp.clicked() {
                                            ctx.send_viewport_cmd(
                                                egui::ViewportCommand::Minimized(true),
                                            );
                                        }

                                        // Settings Modal Trigger
                                        let cfg_resp = tile_frame(p.tile, 10, 5)
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    tabler_icon(ui, "settings", 14.0, p.accent);
                                                    ui.label(
                                                        RichText::new(
                                                            self.tr("Settings", "Pengaturan"),
                                                        )
                                                        .size(12.5)
                                                        .strong()
                                                        .color(p.ink),
                                                    );
                                                });
                                            })
                                            .response
                                            .interact(egui::Sense::click());
                                        if cfg_resp.hovered() {
                                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if cfg_resp.clicked() {
                                            self.show_config_modal = true;
                                        }

                                        // Activity Logs Modal Trigger
                                        let log_count =
                                            self.state.logs.read().map(|l| l.len()).unwrap_or(0);
                                        let log_resp = tile_frame(p.tile, 10, 5)
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    tabler_icon(ui, "terminal", 14.0, p.ink_soft);
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} ({})",
                                                            self.tr("Logs", "Catatan"),
                                                            log_count
                                                        ))
                                                        .size(12.5)
                                                        .color(p.ink),
                                                    );
                                                });
                                            })
                                            .response
                                            .interact(egui::Sense::click());
                                        if log_resp.hovered() {
                                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if log_resp.clicked() {
                                            self.show_logs_modal = true;
                                        }
                                    },
                                );
                            })
                            .response;

                        let drag_resp = ui.interact(
                            tb_resp.rect,
                            egui::Id::new("custom_titlebar_drag"),
                            egui::Sense::click_and_drag(),
                        );
                        if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }

                        ui.add_space(6.0);

                        // 2. Center Hero Tile: HTTPS LAN URL with Inline Copy Icon + QR Code Expand + Start/Stop
                        let is_running = self.active_port.is_some();
                        let hero_bg = if is_running { p.accent } else { p.tile };
                        let hero_fg = if is_running { p.accent_ink } else { p.ink };

                        dialog_frame(hero_bg, 20, 16).show(ui, |ui| {
                            ui.set_min_width(avail_w - 40.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                tabler_icon(
                                    ui,
                                    if is_running { "lock" } else { "alert-circle" },
                                    21.0,
                                    hero_fg,
                                );
                                let headline = if let Some(port) = self.active_port {
                                    format!("https://{}:{}", self.lan_ip, port)
                                } else {
                                    self.tr("HTTPS Server Stopped", "Server HTTPS Berhenti")
                                        .to_string()
                                };
                                ui.label(
                                    RichText::new(&headline)
                                        .size(22.0)
                                        .strong()
                                        .color(hero_fg),
                                );

                                // Inline Copy Icon right next to the HTTPS LAN URL
                                if let Some(port) = self.active_port {
                                    let lan_url = format!("https://{}:{}", self.lan_ip, port);
                                    let copy_icon_resp = tile_frame(p.ground, 8, 6)
                                        .show(ui, |ui| {
                                            tabler_icon(ui, "copy", 15.0, p.ink);
                                        })
                                        .response
                                        .interact(egui::Sense::click())
                                        .on_hover_text(
                                            self.tr("Copy HTTPS LAN URL", "Salin URL HTTPS LAN"),
                                        );
                                    if copy_icon_resp.hovered() {
                                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if copy_icon_resp.clicked() {
                                        ctx.copy_text(lan_url.clone());
                                        self.copied_notice = Some(format!(
                                            "{}: {}",
                                            self.tr("Copied", "Tersalin"),
                                            lan_url
                                        ));
                                    }
                                }
                            });

                            let subtitle = if let Some(notice) = &self.copied_notice {
                                notice.clone()
                            } else if is_running {
                                self.tr(
                                    "HTTPS active by default. Open this address in any browser on the same local network.",
                                    "HTTPS aktif secara bawaan. Buka alamat ini di browser perangkat mana pun di jaringan lokal.",
                                )
                                .to_string()
                            } else {
                                self.tr(
                                    "Start the server to share your folder over HTTPS.",
                                    "Jalankan server untuk membagikan folder melalui HTTPS.",
                                )
                                .to_string()
                            };
                            ui.label(RichText::new(subtitle).size(13.0).color(hero_fg));
                            ui.add_space(6.0);

                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if self.active_port.is_some() {
                                    let qr_bg =
                                        if self.show_qr_expand { p.ground } else { p.tile };
                                    let qr_resp = tile_frame(qr_bg, 12, 8)
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                tabler_icon(ui, "qrcode", 15.0, p.accent);
                                                ui.label(
                                                    RichText::new(self.tr("QR Code", "Kode QR"))
                                                        .size(13.0)
                                                        .strong()
                                                        .color(p.ink),
                                                );
                                                tabler_icon(
                                                    ui,
                                                    if self.show_qr_expand {
                                                        "chevron-up"
                                                    } else {
                                                        "chevron-down"
                                                    },
                                                    14.0,
                                                    p.ink_soft,
                                                );
                                            });
                                        })
                                        .response
                                        .interact(egui::Sense::click());
                                    if qr_resp.hovered() {
                                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if qr_resp.clicked() {
                                        self.show_qr_expand = !self.show_qr_expand;
                                        let target_h =
                                            if self.show_qr_expand { 500.0 } else { 290.0 };
                                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                                            Vec2::new(520.0, target_h),
                                        ));
                                    }

                                    let stop_resp = tile_frame(p.tile, 12, 8)
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                tabler_icon(ui, "player-stop", 15.0, p.status_err);
                                                ui.label(
                                                    RichText::new(self.tr("Stop", "Hentikan"))
                                                        .size(13.0)
                                                        .strong()
                                                        .color(p.status_err),
                                                );
                                            });
                                        })
                                        .response
                                        .interact(egui::Sense::click());
                                    if stop_resp.hovered() {
                                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if stop_resp.clicked() {
                                        self.show_qr_expand = false;
                                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                                            Vec2::new(520.0, 290.0),
                                        ));
                                        self.stop_server();
                                    }
                                } else {
                                    let start_resp = tile_frame(p.accent, 16, 8)
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                tabler_icon(
                                                    ui,
                                                    "player-play",
                                                    16.0,
                                                    p.accent_ink,
                                                );
                                                ui.label(
                                                    RichText::new(
                                                        self.tr("Start Server", "Jalankan Server"),
                                                    )
                                                    .size(13.5)
                                                    .strong()
                                                    .color(p.accent_ink),
                                                );
                                            });
                                        })
                                        .response
                                        .interact(egui::Sense::click());
                                    if start_resp.hovered() {
                                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if start_resp.clicked() {
                                        self.start_server();
                                    }
                                }
                            });

                            // Expanded QR Code Drawer inside the Primary Hero Component
                            if self.show_qr_expand {
                                if let Some(port) = self.active_port {
                                    let lan_url = format!("https://{}:{}", self.lan_ip, port);
                                    ui.add_space(10.0);
                                    tile_frame(p.ground, 16, 14).show(ui, |ui| {
                                        ui.set_min_width(avail_w - 72.0);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 16.0;
                                            let qr_svg =
                                                render_qr_svg(&lan_url, "#161413", "#FAF8F5");
                                            if !qr_svg.is_empty() {
                                                let qr_uri = format!("bytes://qr/{}.svg", lan_url);
                                                ui.add(
                                                    egui::Image::from_bytes(
                                                        qr_uri,
                                                        qr_svg.into_bytes(),
                                                    )
                                                    .fit_to_exact_size(Vec2::splat(136.0))
                                                    .corner_radius(CornerRadius::same(12)),
                                                );
                                            }

                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 6.0;
                                                ui.horizontal(|ui| {
                                                    tabler_icon(ui, "qrcode", 17.0, p.accent);
                                                    ui.label(
                                                        RichText::new(self.tr(
                                                            "Scan to Open LAN Board",
                                                            "Pindai untuk Membuka Papan LAN",
                                                        ))
                                                        .size(15.0)
                                                        .strong()
                                                        .color(p.ink),
                                                    );
                                                });
                                                ui.label(
                                                    RichText::new(&lan_url)
                                                        .size(14.0)
                                                        .strong()
                                                        .color(p.accent),
                                                );
                                                ui.label(
                                                    RichText::new(self.tr(
                                                        "Point your phone or tablet camera at this QR code while connected to the same Wi-Fi.",
                                                        "Arahkan kamera ponsel atau tablet Anda ke kode QR ini saat terhubung ke Wi-Fi yang sama.",
                                                    ))
                                                    .size(12.5)
                                                    .color(p.ink_soft),
                                                );
                                            });
                                        });
                                    });
                                }
                            }
                        });

                        ui.add_space(6.0);

                        // 3. Active Shared Folder Tile (Quick Summary + Quick Change Folder button)
                        tile_frame(p.tile, 16, 13).show(ui, |ui| {
                            ui.set_min_width(avail_w - 32.0);
                            ui.horizontal(|ui| {
                                tabler_icon(ui, "folder-open", 18.0, p.accent);
                                ui.label(
                                    RichText::new(&self.folder_input)
                                        .size(13.5)
                                        .strong()
                                        .color(p.ink),
                                );

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let pick_resp = tile_frame(p.tile_alt, 10, 6)
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    tabler_icon(ui, "folder", 14.0, p.accent);
                                                    ui.label(
                                                        RichText::new(
                                                            self.tr("Change...", "Ubah..."),
                                                        )
                                                        .size(12.5)
                                                        .strong()
                                                        .color(p.ink),
                                                    );
                                                });
                                            })
                                            .response
                                            .interact(egui::Sense::click());
                                        if pick_resp.hovered() {
                                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if pick_resp.clicked() {
                                            if let Some(picked) =
                                                rfd::FileDialog::new().pick_folder()
                                            {
                                                self.folder_input = picked.display().to_string();
                                                let _ = self.sync_config_to_server();
                                                self.state.push_log(
                                                    "FOLDER",
                                                    format!(
                                                        "Shared folder: {}",
                                                        self.folder_input
                                                    ),
                                                );
                                            }
                                        }
                                    },
                                );
                            });
                        });

                        if let Some(err) = &self.status_error {
                            ui.add_space(4.0);
                            tile_frame(p.status_err, 14, 10).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    tabler_icon(ui, "alert-circle", 16.0, p.accent_ink);
                                    ui.label(
                                        RichText::new(err)
                                            .size(13.0)
                                            .strong()
                                            .color(p.accent_ink),
                                    );
                                });
                            });
                        }

                        ui.add_space(6.0);

                        // 4. Minimalist Bottom Telemetry Status Bar (Auto-scaled KB/s, MB/s, GB/s)
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;

                            // Minimalist Upload Rate (auto KB/s, MB/s, GB/s)
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                tabler_icon(ui, "arrow-up", 13.0, p.accent);
                                ui.label(
                                    RichText::new(format_transfer_rate(traffic.up_kbps))
                                        .size(12.0)
                                        .color(p.ink_soft),
                                );
                            });

                            // Minimalist Download Rate (auto KB/s, MB/s, GB/s)
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                tabler_icon(ui, "arrow-down", 13.0, p.accent);
                                ui.label(
                                    RichText::new(format_transfer_rate(traffic.down_kbps))
                                        .size(12.0)
                                        .color(p.ink_soft),
                                );
                            });

                            // Minimalist Security Indicator
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    let locked = self.password_enabled
                                        && !self.password_input.trim().is_empty();
                                    let label = if locked {
                                        self.tr("HTTPS + Password", "HTTPS + Sandi")
                                    } else {
                                        self.tr("HTTPS LAN", "HTTPS LAN")
                                    };
                                    ui.label(
                                        RichText::new(label).size(12.0).color(p.ink_muted),
                                    );
                                    tabler_icon(
                                        ui,
                                        if locked { "lock" } else { "lock-open" },
                                        12.5,
                                        if locked { p.accent } else { p.ink_muted },
                                    );
                                },
                            );
                        });
                    });
            });

        // MODAL 1: CONFIGURATION / SETTINGS MODAL (Appearance Mode, Language, Folder, Port, Password, Permissions)
        if self.show_config_modal {
            egui::Modal::new(egui::Id::new("xshared_config_modal")).show(ctx, |ui| {
                ui.set_width(420.0);
                dialog_frame(p.tile, 20, 18).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 10.0);

                    ui.horizontal(|ui| {
                        tabler_icon(ui, "settings", 20.0, p.accent);
                        ui.label(
                            RichText::new(self.tr("Configuration", "Konfigurasi"))
                                .size(18.0)
                                .strong()
                                .color(p.ink),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let close_resp = tile_frame(p.tile_alt, 8, 5)
                                .show(ui, |ui| {
                                    tabler_icon(ui, "x", 15.0, p.ink);
                                })
                                .response
                                .interact(egui::Sense::click());
                            if close_resp.hovered() {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if close_resp.clicked() {
                                self.show_config_modal = false;
                            }
                        });
                    });

                    // 1. Appearance Mode (System / Dark / Light)
                    ui.label(
                        RichText::new(self.tr("Appearance Mode", "Mode Tampilan"))
                            .size(13.0)
                            .strong()
                            .color(p.ink_soft),
                    );
                    ui.horizontal(|ui| {
                        for option in [ColorMode::System, ColorMode::Dark, ColorMode::Light] {
                            let selected = self.mode == option;
                            let bg = if selected { p.accent } else { p.tile_alt };
                            let fg = if selected { p.accent_ink } else { p.ink };

                            let resp = tile_frame(bg, 12, 7)
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        tabler_icon(ui, option.icon_name(), 15.0, fg);
                                        ui.label(
                                            RichText::new(option.label())
                                                .size(13.0)
                                                .strong()
                                                .color(fg),
                                        );
                                    });
                                })
                                .response
                                .interact(egui::Sense::click());
                            if resp.hovered() {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() && !selected {
                                self.mode = option;
                            }
                        }
                    });

                    // 2. Language (English Default / Bahasa Indonesia)
                    ui.label(
                        RichText::new(self.tr("Language", "Bahasa"))
                            .size(13.0)
                            .strong()
                            .color(p.ink_soft),
                    );
                    ui.horizontal(|ui| {
                        for lang_opt in [AppLang::En, AppLang::Id] {
                            let selected = self.lang == lang_opt;
                            let bg = if selected { p.accent } else { p.tile_alt };
                            let fg = if selected { p.accent_ink } else { p.ink };

                            let resp = tile_frame(bg, 12, 7)
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        tabler_icon(ui, "world", 15.0, fg);
                                        ui.label(
                                            RichText::new(lang_opt.label())
                                                .size(13.0)
                                                .strong()
                                                .color(fg),
                                        );
                                    });
                                })
                                .response
                                .interact(egui::Sense::click());
                            if resp.hovered() {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() && !selected {
                                self.lang = lang_opt;
                            }
                        }
                    });

                    // 3. Shared Folder Path
                    ui.label(
                        RichText::new(self.tr("Shared Folder", "Folder Dibagikan"))
                            .size(13.0)
                            .strong()
                            .color(p.ink_soft),
                    );
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.folder_input)
                                .desired_width(275.0),
                        );
                        let browse_resp = tile_frame(p.tile_alt, 10, 6)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    tabler_icon(ui, "folder", 14.0, p.accent);
                                    ui.label(
                                        RichText::new(self.tr("Browse", "Pilih"))
                                            .size(13.0)
                                            .strong()
                                            .color(p.ink),
                                    );
                                });
                            })
                            .response
                            .interact(egui::Sense::click());
                        if browse_resp.hovered() {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if browse_resp.clicked() {
                            if let Some(picked) = rfd::FileDialog::new().pick_folder() {
                                self.folder_input = picked.display().to_string();
                                let _ = self.sync_config_to_server();
                            }
                        }
                    });

                    // 4. HTTP Port & Password Protection
                    ui.label(
                        RichText::new(self.tr("Network & Security", "Jaringan & Keamanan"))
                            .size(13.0)
                            .strong()
                            .color(p.ink_soft),
                    );
                    let lbl_require_pw = self.tr("Require Password", "Kunci Kata Sandi");
                    let lbl_pw_hint = self.tr("Browser access password...", "Kata sandi akses browser...");
                    let lbl_show_pw = self.tr("Show", "Lihat");
                    let lbl_allow_del = self.tr(
                        "Allow browser visitors to delete files",
                        "Izinkan pengunjung browser menghapus berkas",
                    );
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("HTTP Port:").size(13.0).color(p.ink));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.port_input)
                                .desired_width(72.0),
                        );

                        if ui
                            .checkbox(
                                &mut self.password_enabled,
                                lbl_require_pw,
                            )
                            .changed()
                        {
                            let _ = self.sync_config_to_server();
                        }
                    });

                    if self.password_enabled {
                        ui.horizontal(|ui| {
                            let pw_edit = egui::TextEdit::singleline(&mut self.password_input)
                                .password(!self.show_password)
                                .hint_text(lbl_pw_hint)
                                .desired_width(240.0);
                            if ui.add(pw_edit).changed() {
                                let _ = self.sync_config_to_server();
                            }
                            ui.checkbox(&mut self.show_password, lbl_show_pw);
                        });
                    }

                    if ui
                        .checkbox(
                            &mut self.allow_delete,
                            lbl_allow_del,
                        )
                        .changed()
                    {
                        let _ = self.sync_config_to_server();
                    }

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let apply_resp = tile_frame(p.accent, 14, 8)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    tabler_icon(ui, "check", 15.0, p.accent_ink);
                                    ui.label(
                                        RichText::new(self.tr("Save & Apply", "Simpan & Terapkan"))
                                            .size(13.5)
                                            .strong()
                                            .color(p.accent_ink),
                                    );
                                });
                            })
                            .response
                            .interact(egui::Sense::click());
                        if apply_resp.hovered() {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if apply_resp.clicked() {
                            self.start_server();
                            self.show_config_modal = false;
                        }
                    });
                });
            });
        }

        // MODAL 2: ACTIVITY LOGS MODAL
        if self.show_logs_modal {
            egui::Modal::new(egui::Id::new("xshared_logs_modal")).show(ctx, |ui| {
                ui.set_width(460.0);
                dialog_frame(p.tile, 20, 18).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        tabler_icon(ui, "terminal", 20.0, p.accent);
                        ui.label(
                            RichText::new(self.tr("Network Activity Logs", "Catatan Aktivitas Jaringan"))
                                .size(18.0)
                                .strong()
                                .color(p.ink),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let close_resp = tile_frame(p.tile_alt, 8, 5)
                                .show(ui, |ui| {
                                    tabler_icon(ui, "x", 15.0, p.ink);
                                })
                                .response
                                .interact(egui::Sense::click());
                            if close_resp.hovered() {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if close_resp.clicked() {
                                self.show_logs_modal = false;
                            }

                            let clear_resp = tile_frame(p.tile_alt, 10, 5)
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        tabler_icon(ui, "trash", 14.0, p.ink_soft);
                                        ui.label(
                                            RichText::new(self.tr("Clear", "Bersihkan"))
                                                .size(12.5)
                                                .color(p.ink),
                                        );
                                    });
                                })
                                .response
                                .interact(egui::Sense::click());
                            if clear_resp.hovered() {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if clear_resp.clicked() {
                                if let Ok(mut logs) = self.state.logs.write() {
                                    logs.clear();
                                }
                            }
                        });
                    });

                    ui.add_space(8.0);
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            if let Ok(logs) = self.state.logs.read() {
                                if logs.is_empty() {
                                    tile_frame(p.tile_alt, 14, 12).show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.label(
                                            RichText::new(self.tr(
                                                "No requests recorded yet.",
                                                "Belum ada permintaan tercatat.",
                                            ))
                                            .size(13.0)
                                            .color(p.ink_soft),
                                        );
                                    });
                                } else {
                                    for (idx, entry) in logs.iter().rev().enumerate() {
                                        let row_bg = if idx % 2 == 0 { p.tile_alt } else { p.ground };
                                        let icon_name = match entry.action.as_str() {
                                            "UPLOAD" => "upload",
                                            "DOWNLOAD" | "DOWNLOAD-ZIP" => "download",
                                            "MKDIR" | "FOLDER" => "folder-plus",
                                            "DELETE" => "trash",
                                            "AUTH" => "lock-open",
                                            "AUTH-FAIL" | "ERROR" => "alert-circle",
                                            _ => "wifi",
                                        };
                                        let icon_color = match entry.action.as_str() {
                                            "UPLOAD" | "SERVER" | "AUTH" => p.status_ok,
                                            "AUTH-FAIL" | "ERROR" | "DELETE" => p.status_err,
                                            _ => p.accent,
                                        };
                                        tile_frame(row_bg, 12, 8).show(ui, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                tabler_icon(ui, icon_name, 15.0, icon_color);
                                                ui.label(
                                                    RichText::new(&entry.timestamp)
                                                        .size(12.5)
                                                        .color(p.ink_muted),
                                                );
                                                ui.label(
                                                    RichText::new(&entry.action)
                                                        .size(12.5)
                                                        .strong()
                                                        .color(p.accent),
                                                );
                                                ui.label(
                                                    RichText::new(&entry.detail)
                                                        .size(13.0)
                                                        .color(p.ink),
                                                );
                                            });
                                        });
                                    }
                                }
                            }
                        });
                });
            });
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

fn parse_cli_config() -> (ServerConfig, bool) {
    let default_dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));

    let mut config = ServerConfig {
        shared_dir: default_dir,
        port: find_available_port(8787),
        password: None,
        allow_delete: false,
    };
    let mut headless = false;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--headless" => {
                headless = true;
            }
            "--dir" => {
                if let Some(val) = args.get(i + 1) {
                    config.shared_dir = PathBuf::from(val);
                    i += 1;
                }
            }
            "--port" => {
                if let Some(val) = args.get(i + 1) {
                    if let Ok(p) = val.parse::<u16>() {
                        config.port = p;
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
            }
            _ => {}
        }
        i += 1;
    }

    (config, headless)
}

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--generate-icons") {
        generate_icon_assets().expect("Failed to generate application icon assets");
        return Ok(());
    }
    let (config, headless) = parse_cli_config();
    let port = config.port;
    let state = SharedServerState::new(config);
    let rt = Arc::new(Runtime::new().expect("Failed to initialize Tokio runtime"));

    if headless {
        let lan_ip = detect_lan_ip();
        println!("xshared running in headless HTTPS mode:");
        println!("  Localhost : https://127.0.0.1:{}", port);
        println!("  LAN URL   : https://{}:{}", lan_ip, port);

        rt.block_on(async move {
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
            .with_inner_size([520.0, 290.0])
            .with_min_inner_size([440.0, 270.0])
            .with_decorations(false)
            .with_transparent(true)
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            .with_icon(Arc::new(app_icon))
            .with_title("xshared"),
        ..Default::default()
    };

    eframe::run_native(
        "xshared",
        native_options,
        Box::new(move |cc| Ok(Box::new(XSharedDesktopApp::new(cc, rt, state)))),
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
