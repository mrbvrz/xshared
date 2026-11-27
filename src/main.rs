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
use server::{detect_lan_ip, run_http_server, ServerConfig, SharedServerState};
use tabler::tabler_icon;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;

const UNCUT_TTF: &[u8] = include_bytes!("../assets/fonts/UncutSans-Variable.ttf");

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
    // Surfaces separate by tone steps rather than thin 1px borders (tasteskill / Hallmark rule).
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
    visuals.extreme_bg_color = p.tile_alt;
    visuals.faint_bg_color = p.tile;
    visuals.override_text_color = Some(p.ink);

    // Zero border strokes on resting widgets: pure filled tiles with 8px radius
    visuals.widgets.noninteractive.bg_fill = p.tile;
    visuals.widgets.noninteractive.weak_bg_fill = p.tile;
    visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.5, p.ink);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    visuals.widgets.inactive.bg_fill = p.tile_alt;
    visuals.widgets.inactive.weak_bg_fill = p.tile_alt;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.5, p.ink);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = p.tile_active;
    visuals.widgets.hovered.weak_bg_fill = p.tile_active;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.5, p.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, p.ink);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    visuals.widgets.active.bg_fill = p.accent;
    visuals.widgets.active.weak_bg_fill = p.accent;
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals.widgets.active.fg_stroke = Stroke::new(1.5, p.accent_ink);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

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
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(padding_x, padding_y))
}

struct XSharedDesktopApp {
    rt: Arc<Runtime>,
    state: Arc<SharedServerState>,
    mode: ColorMode,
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

        let mut app = Self {
            rt,
            state: initial_state,
            mode,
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

    fn sync_config_to_server(&mut self) -> Result<u16, String> {
        let path = PathBuf::from(self.folder_input.trim());
        if !path.exists() || !path.is_dir() {
            return Err("Folder yang dipilih tidak ditemukan atau bukan direktori.".to_string());
        }
        let port: u16 = self
            .port_input
            .trim()
            .parse()
            .map_err(|_| "Nomor port harus berupa angka antara 1024 hingga 65535.".to_string())?;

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
                state_clone.push_log("GALAT", e);
            }
        });

        self.shutdown_tx = Some(tx);
        self.active_port = Some(port);
        self.status_error = None;
    }

    fn stop_server(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
            self.state.push_log("SERVER", "Server HTTP dihentikan");
        }
        self.active_port = None;
    }
}

impl eframe::App for XSharedDesktopApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(500));
        let is_dark = self.mode.resolve_is_dark(ctx);
        let p = CukupBoardPalette::from_is_dark(is_dark);
        apply_board_visuals(ctx, &p);

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(p.ground).inner_margin(Margin::same(12)))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                let avail_w = ui.available_width();

                // ROW 1: The Well-Kept Board Header (Brand Tile + Live LAN Endpoint Tile)
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                    let brand_w = (avail_w * 0.44).floor();
                    let status_w = (avail_w - brand_w - 8.0).max(240.0);

                    // Tile 1A: Brand Wordmark & Mode Switcher
                    ui.allocate_ui_with_layout(
                        Vec2::new(brand_w, 128.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            tile_frame(p.tile, 18, 16).show(ui, |ui| {
                                ui.set_min_size(Vec2::new(brand_w - 36.0, 96.0));
                                ui.horizontal(|ui| {
                                    tabler_icon(ui, "server", 24.0, p.accent);
                                    ui.label(
                                        RichText::new("xshared")
                                            .size(28.0)
                                            .strong()
                                            .color(p.ink),
                                    );
                                });
                                ui.label(
                                    RichText::new("Papan berbagi berkas jaringan lokal")
                                        .size(14.0)
                                        .color(p.ink_soft),
                                );
                                ui.add_space(6.0);

                                // 3-state Mode Switcher (System / Dark / Light) with Tabler SVG icons
                                ui.horizontal(|ui| {
                                    for option in [ColorMode::System, ColorMode::Dark, ColorMode::Light] {
                                        let selected = self.mode == option;
                                        let bg = if selected { p.accent } else { p.tile_alt };
                                        let fg = if selected { p.accent_ink } else { p.ink };

                                        let resp = tile_frame(bg, 10, 6)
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
                            });
                        },
                    );

                    // Tile 1B: Live LAN Broadcast & Server Action Tile
                    ui.allocate_ui_with_layout(
                        Vec2::new(status_w, 128.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            let is_running = self.active_port.is_some();
                            let tile_bg = if is_running { p.accent } else { p.tile };
                            let tile_fg = if is_running { p.accent_ink } else { p.ink };

                            tile_frame(tile_bg, 18, 16).show(ui, |ui| {
                                ui.set_min_size(Vec2::new(status_w - 36.0, 96.0));
                                ui.horizontal(|ui| {
                                    tabler_icon(
                                        ui,
                                        if is_running { "wifi" } else { "alert-circle" },
                                        20.0,
                                        tile_fg,
                                    );
                                    let headline = if let Some(port) = self.active_port {
                                        format!("http://{}:{}", self.lan_ip, port)
                                    } else {
                                        "Server HTTP Berhenti".to_string()
                                    };
                                    ui.label(
                                        RichText::new(headline)
                                            .size(22.0)
                                            .strong()
                                            .color(tile_fg),
                                    );
                                });

                                let subtitle = if let Some(notice) = &self.copied_notice {
                                    notice.clone()
                                } else if is_running {
                                    "Buka alamat ini dari browser perangkat mana pun di Wi-Fi/LAN yang sama.".to_string()
                                } else {
                                    "Klik Jalankan Server untuk membuka akses folder di jaringan lokal.".to_string()
                                };
                                ui.label(RichText::new(subtitle).size(13.5).color(tile_fg));
                                ui.add_space(6.0);

                                ui.horizontal(|ui| {
                                    if let Some(port) = self.active_port {
                                        let lan_url = format!("http://{}:{}", self.lan_ip, port);
                                        let local_url = format!("http://127.0.0.1:{}", port);

                                        // Copy LAN URL Button
                                        let copy_resp = tile_frame(p.ground, 12, 6)
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 6.0;
                                                    tabler_icon(ui, "copy", 15.0, p.ink);
                                                    ui.label(
                                                        RichText::new("Salin URL LAN")
                                                            .size(13.0)
                                                            .strong()
                                                            .color(p.ink),
                                                    );
                                                });
                                            })
                                            .response
                                            .interact(egui::Sense::click());
                                        if copy_resp.hovered() {
                                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if copy_resp.clicked() {
                                            ctx.copy_text(lan_url.clone());
                                            self.copied_notice = Some(format!("Tersalin ke papan klip: {}", lan_url));
                                            self.state.push_log("UI", format!("URL disalin: {}", lan_url));
                                        }

                                        // Copy Localhost Button
                                        let loc_resp = tile_frame(p.tile, 10, 6)
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    tabler_icon(ui, "device-desktop", 15.0, p.ink_soft);
                                                    ui.label(
                                                        RichText::new("Localhost")
                                                            .size(13.0)
                                                            .color(p.ink),
                                                    );
                                                });
                                            })
                                            .response
                                            .interact(egui::Sense::click());
                                        if loc_resp.hovered() {
                                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if loc_resp.clicked() {
                                            ctx.copy_text(local_url.clone());
                                            self.copied_notice = Some(format!("Tersalin: {}", local_url));
                                        }

                                        // Stop Server Button
                                        let stop_resp = tile_frame(p.tile, 10, 6)
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    tabler_icon(ui, "player-stop", 15.0, p.status_err);
                                                    ui.label(
                                                        RichText::new("Hentikan")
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
                                            self.stop_server();
                                        }
                                    } else {
                                        let start_resp = tile_frame(p.accent, 14, 7)
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 6.0;
                                                    tabler_icon(ui, "player-play", 16.0, p.accent_ink);
                                                    ui.label(
                                                        RichText::new("Jalankan Server")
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
                            });
                        },
                    );
                });

                // ROW 2: Directory Tile + Security & Port Tile
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                    let half_w = ((avail_w - 8.0) * 0.5).floor();

                    // Tile 2A: Shared Folder Configuration
                    ui.allocate_ui_with_layout(
                        Vec2::new(half_w, 134.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            tile_frame(p.tile, 18, 16).show(ui, |ui| {
                                ui.set_min_size(Vec2::new(half_w - 36.0, 102.0));
                                ui.horizontal(|ui| {
                                    tabler_icon(ui, "folder-open", 19.0, p.accent);
                                    ui.label(
                                        RichText::new("Folder Dibagikan")
                                            .size(16.0)
                                            .strong()
                                            .color(p.ink),
                                    );
                                });

                                ui.add_space(4.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.folder_input)
                                        .desired_width(half_w - 40.0),
                                );

                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    let pick_resp = tile_frame(p.tile_alt, 12, 6)
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                tabler_icon(ui, "folder", 15.0, p.accent);
                                                ui.label(
                                                    RichText::new("Pilih Folder...")
                                                        .size(13.0)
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
                                        if let Some(picked) = rfd::FileDialog::new().pick_folder() {
                                            self.folder_input = picked.display().to_string();
                                            let _ = self.sync_config_to_server();
                                            self.state.push_log(
                                                "FOLDER",
                                                format!("Folder aktif: {}", self.folder_input),
                                            );
                                        }
                                    }

                                    if ui
                                        .checkbox(&mut self.allow_delete, "Izinkan hapus dari web")
                                        .changed()
                                    {
                                        let _ = self.sync_config_to_server();
                                    }
                                });
                            });
                        },
                    );

                    // Tile 2B: Port & Password Protection Tile
                    ui.allocate_ui_with_layout(
                        Vec2::new(avail_w - half_w - 8.0, 134.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            tile_frame(p.tile, 18, 16).show(ui, |ui| {
                                ui.set_min_size(Vec2::new(avail_w - half_w - 44.0, 102.0));
                                ui.horizontal(|ui| {
                                    tabler_icon(
                                        ui,
                                        if self.password_enabled { "lock" } else { "lock-open" },
                                        19.0,
                                        p.accent,
                                    );
                                    ui.label(
                                        RichText::new("Port & Kunci Kata Sandi")
                                            .size(16.0)
                                            .strong()
                                            .color(p.ink),
                                    );
                                });

                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Port:").size(13.5).color(p.ink_soft));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.port_input)
                                            .desired_width(68.0),
                                    );

                                    let apply_resp = tile_frame(p.tile_alt, 10, 6)
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 5.0;
                                                tabler_icon(ui, "refresh", 14.0, p.accent);
                                                ui.label(
                                                    RichText::new("Terapkan Port")
                                                        .size(13.0)
                                                        .strong()
                                                        .color(p.ink),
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
                                    }
                                });

                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    if ui
                                        .checkbox(&mut self.password_enabled, "Kunci Sandi")
                                        .changed()
                                    {
                                        let _ = self.sync_config_to_server();
                                    }

                                    if self.password_enabled {
                                        let pw_edit = egui::TextEdit::singleline(&mut self.password_input)
                                            .password(!self.show_password)
                                            .hint_text("Kata sandi browser...")
                                            .desired_width(140.0);
                                        if ui.add(pw_edit).changed() {
                                            let _ = self.sync_config_to_server();
                                        }
                                        ui.checkbox(&mut self.show_password, "Lihat");
                                    } else {
                                        ui.label(
                                            RichText::new("Tanpa kata sandi di LAN")
                                                .size(13.0)
                                                .color(p.ink_muted),
                                        );
                                    }
                                });
                            });
                        },
                    );
                });

                if let Some(err) = &self.status_error {
                    tile_frame(p.status_err, 16, 10).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            tabler_icon(ui, "alert-circle", 18.0, p.accent_ink);
                            ui.label(RichText::new(err).size(13.5).strong().color(p.accent_ink));
                        });
                    });
                }

                // ROW 3: Live Departure Board Activity Log ("Rows as a board": 4px gap between filled bands)
                let remaining_h = ui.available_height().max(150.0);
                tile_frame(p.tile, 18, 16).show(ui, |ui| {
                    ui.set_min_size(Vec2::new(avail_w - 36.0, remaining_h - 32.0));
                    ui.horizontal(|ui| {
                        tabler_icon(ui, "terminal", 19.0, p.accent);
                        ui.label(
                            RichText::new("Papan Aktivitas Jaringan")
                                .size(16.0)
                                .strong()
                                .color(p.ink),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let clear_resp = tile_frame(p.tile_alt, 10, 5)
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        tabler_icon(ui, "trash", 14.0, p.ink_soft);
                                        ui.label(
                                            RichText::new("Bersihkan")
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

                    ui.add_space(6.0);

                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            if let Ok(logs) = self.state.logs.read() {
                                if logs.is_empty() {
                                    tile_frame(p.tile_alt, 14, 12).show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.label(
                                            RichText::new(
                                                "Belum ada permintaan masuk. Buka alamat URL LAN di browser untuk mengunduh atau mengunggah berkas.",
                                            )
                                            .size(13.5)
                                            .color(p.ink_soft),
                                        );
                                    });
                                } else {
                                    for (idx, entry) in logs.iter().rev().enumerate() {
                                        let row_bg = if idx % 2 == 0 { p.tile_alt } else { p.ground };
                                        let icon_name = match entry.action.as_str() {
                                            "UNGGAH" => "upload",
                                            "UNDUH" | "UNDUH-ZIP" => "download",
                                            "FOLDER-BARU" | "FOLDER" => "folder-plus",
                                            "HAPUS" => "trash",
                                            "AUTH" => "lock-open",
                                            "AUTH-GAGAL" | "GALAT" => "alert-circle",
                                            _ => "wifi",
                                        };
                                        let icon_color = match entry.action.as_str() {
                                            "UNGGAH" | "SERVER" | "AUTH" => p.status_ok,
                                            "AUTH-GAGAL" | "GALAT" | "HAPUS" => p.status_err,
                                            _ => p.accent,
                                        };
                                        tile_frame(row_bg, 12, 8).show(ui, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                tabler_icon(ui, icon_name, 16.0, icon_color);
                                                ui.label(
                                                    RichText::new(&entry.timestamp)
                                                        .size(13.0)
                                                        .color(p.ink_muted),
                                                );
                                                ui.label(
                                                    RichText::new(&entry.action)
                                                        .size(13.0)
                                                        .strong()
                                                        .color(p.accent),
                                                );
                                                ui.label(
                                                    RichText::new(&entry.detail)
                                                        .size(13.5)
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
        generate_icon_assets().expect("Gagal membuat berkas ikon aplikasi");
        return Ok(());
    }
    let (config, headless) = parse_cli_config();
    let port = config.port;
    let state = SharedServerState::new(config);
    let rt = Arc::new(Runtime::new().expect("Gagal menginisialisasi runtime Tokio"));

    if headless {
        let lan_ip = detect_lan_ip();
        println!("xshared berjalan dalam mode headless:");
        println!("  Localhost : http://127.0.0.1:{}", port);
        println!("  LAN URL   : http://{}:{}", lan_ip, port);

        rt.block_on(async move {
            let (_tx, rx) = oneshot::channel::<()>();
            if let Err(e) = run_http_server(state, port, rx).await {
                eprintln!("Kesalahan server: {}", e);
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
            .with_inner_size([840.0, 600.0])
            .with_min_inner_size([660.0, 500.0])
            .with_icon(Arc::new(app_icon))
            .with_title("xshared: Papan Berkas Jaringan Lokal"),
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

    println!("Berhasil membuat aset ikon lintas platform (.svg, .png, .icns, .ico) di assets/icons/");
    Ok(())
}
