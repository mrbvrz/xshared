#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod icon;
mod server;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Frame, Margin, RichText,
    Stroke, Vec2,
};
use server::{detect_lan_ip, run_http_server, ServerConfig, SharedServerState};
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

struct CukupPalette {
    is_dark: bool,
    canvas: Color32,
    panel: Color32,
    elevated: Color32,
    border: Color32,
    text_primary: Color32,
    text_secondary: Color32,
    text_muted: Color32,
    accent: Color32,
    inverse: Color32,
    interactive: Color32,
    interactive_hover: Color32,
    interactive_active: Color32,
    status_ok: Color32,
    status_error: Color32,
}

impl CukupPalette {
    // Dark uses Cukup Kopi; Light uses Cukup Terang
    fn from_is_dark(is_dark: bool) -> Self {
        if is_dark {
            Self {
                is_dark: true,
                canvas: Color32::from_rgb(0x16, 0x14, 0x13),
                panel: Color32::from_rgb(0x11, 0x10, 0x0E),
                elevated: Color32::from_rgb(0x1E, 0x1B, 0x19),
                border: Color32::from_rgb(0x7E, 0x75, 0x6C),
                text_primary: Color32::from_rgb(0xE0, 0xD8, 0xD0),
                text_secondary: Color32::from_rgb(0xC8, 0xBE, 0xB4),
                text_muted: Color32::from_rgb(0x9C, 0x92, 0x87),
                accent: Color32::from_rgb(0xE8, 0x7D, 0x4B),
                inverse: Color32::from_rgb(0x16, 0x14, 0x13),
                interactive: Color32::from_rgb(0x22, 0x1E, 0x1B),
                interactive_hover: Color32::from_rgb(0x2B, 0x26, 0x23),
                interactive_active: Color32::from_rgb(0x34, 0x2F, 0x2A),
                status_ok: Color32::from_rgb(0x7D, 0xAE, 0x72),
                status_error: Color32::from_rgb(0xE0, 0x77, 0x70),
            }
        } else {
            Self {
                is_dark: false,
                canvas: Color32::from_rgb(0xFA, 0xF8, 0xF5),
                panel: Color32::from_rgb(0xF2, 0xEF, 0xE9),
                elevated: Color32::from_rgb(0xFF, 0xFF, 0xFF),
                border: Color32::from_rgb(0x82, 0x7A, 0x70),
                text_primary: Color32::from_rgb(0x2C, 0x28, 0x25),
                text_secondary: Color32::from_rgb(0x5A, 0x52, 0x4A),
                text_muted: Color32::from_rgb(0x6E, 0x66, 0x5D),
                accent: Color32::from_rgb(0xB0, 0x4F, 0x12),
                inverse: Color32::from_rgb(0xFA, 0xF8, 0xF5),
                interactive: Color32::from_rgb(0xEB, 0xE6, 0xDE),
                interactive_hover: Color32::from_rgb(0xE2, 0xDC, 0xD4),
                interactive_active: Color32::from_rgb(0xD8, 0xD2, 0xC8),
                status_ok: Color32::from_rgb(0x21, 0x63, 0x30),
                status_error: Color32::from_rgb(0xA3, 0x30, 0x37),
            }
        }
    }
}

fn apply_cukup_palette(ctx: &egui::Context, p: &CukupPalette) {
    let mut visuals = if p.is_dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.panel_fill = p.canvas;
    visuals.window_fill = p.elevated;
    visuals.extreme_bg_color = p.panel;
    visuals.faint_bg_color = p.panel;
    visuals.override_text_color = Some(p.text_primary);

    visuals.widgets.noninteractive.bg_fill = p.panel;
    visuals.widgets.noninteractive.weak_bg_fill = p.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(4);

    visuals.widgets.inactive.bg_fill = p.interactive;
    visuals.widgets.inactive.weak_bg_fill = p.interactive;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);

    visuals.widgets.hovered.bg_fill = p.interactive_hover;
    visuals.widgets.hovered.weak_bg_fill = p.interactive_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(4);

    visuals.widgets.active.bg_fill = p.interactive_active;
    visuals.widgets.active.weak_bg_fill = p.interactive_active;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, p.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(4);

    visuals.selection.bg_fill = p.accent;
    visuals.selection.stroke = Stroke::new(1.0, p.inverse);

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
}

impl XSharedDesktopApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        rt: Arc<Runtime>,
        initial_state: Arc<SharedServerState>,
    ) -> Self {
        setup_uncut_sans(&cc.egui_ctx);
        let mode = ColorMode::System;
        let is_dark = mode.resolve_is_dark(&cc.egui_ctx);
        let palette = CukupPalette::from_is_dark(is_dark);
        apply_cukup_palette(&cc.egui_ctx, &palette);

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
        let p = CukupPalette::from_is_dark(is_dark);
        apply_cukup_palette(ctx, &p);

        egui::TopBottomPanel::top("top_header")
            .frame(
                Frame::NONE
                    .fill(p.panel)
                    .inner_margin(Margin::symmetric(20, 14))
                    .stroke(Stroke::new(1.0, p.border)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("xshared")
                            .size(20.0)
                            .strong()
                            .color(p.accent),
                    );
                    ui.label(
                        RichText::new("Server HTTP Berbagi Folder Jaringan Lokal")
                            .size(13.5)
                            .color(p.text_secondary),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        for option in [ColorMode::Light, ColorMode::Dark, ColorMode::System] {
                            let selected = self.mode == option;
                            let btn = egui::Button::new(
                                RichText::new(option.label())
                                    .size(12.5)
                                    .color(if selected { p.inverse } else { p.text_primary }),
                            )
                            .fill(if selected { p.accent } else { p.interactive })
                            .min_size(Vec2::new(72.0, 32.0));

                            if ui.add(btn).clicked() && !selected {
                                self.mode = option;
                            }
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(p.canvas)
                    .inner_margin(Margin::symmetric(20, 18)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(10.0, 12.0);

                // Server Status & LAN URL Box
                Frame::NONE
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let is_running = self.active_port.is_some();
                            let status_text = if is_running {
                                "STATUS SERVER: AKTIF"
                            } else {
                                "STATUS SERVER: BERHENTI"
                            };
                            let status_color = if is_running {
                                p.status_ok
                            } else {
                                p.status_error
                            };

                            ui.label(
                                RichText::new(status_text)
                                    .size(13.0)
                                    .strong()
                                    .color(status_color),
                            );

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if is_running {
                                        let stop_btn = egui::Button::new(
                                            RichText::new("Hentikan Server")
                                                .size(13.5)
                                                .color(p.status_error),
                                        )
                                        .min_size(Vec2::new(130.0, 36.0));
                                        if ui.add(stop_btn).clicked() {
                                            self.stop_server();
                                        }

                                        let restart_btn = egui::Button::new(
                                            RichText::new("Terapkan & Muat Ulang")
                                                .size(13.5)
                                                .strong()
                                                .color(p.inverse),
                                        )
                                        .fill(p.accent)
                                        .min_size(Vec2::new(165.0, 36.0));
                                        if ui.add(restart_btn).clicked() {
                                            self.start_server();
                                        }
                                    } else {
                                        let start_btn = egui::Button::new(
                                            RichText::new("Jalankan Server")
                                                .size(13.5)
                                                .strong()
                                                .color(p.inverse),
                                        )
                                        .fill(p.accent)
                                        .min_size(Vec2::new(145.0, 36.0));
                                        if ui.add(start_btn).clicked() {
                                            self.start_server();
                                        }
                                    }
                                },
                            );
                        });

                        if let Some(port) = self.active_port {
                            ui.add_space(6.0);
                            let lan_url = format!("http://{}:{}", self.lan_ip, port);
                            let local_url = format!("http://127.0.0.1:{}", port);

                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Alamat Jaringan (LAN):")
                                        .size(13.5)
                                        .color(p.text_secondary),
                                );
                                ui.label(
                                    RichText::new(&lan_url)
                                        .size(15.0)
                                        .strong()
                                        .color(p.accent),
                                );
                                if ui
                                    .add(
                                        egui::Button::new("Salin URL LAN")
                                            .min_size(Vec2::new(105.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    ctx.copy_text(lan_url.clone());
                                    self.state.push_log("UI", format!("URL disalin: {}", lan_url));
                                }
                                if ui
                                    .add(
                                        egui::Button::new("Salin Localhost")
                                            .min_size(Vec2::new(110.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    ctx.copy_text(local_url);
                                }
                            });
                        }

                        if let Some(err) = &self.status_error {
                            ui.add_space(4.0);
                            ui.label(RichText::new(err).size(13.0).color(p.status_error));
                        }
                    });

                // Configuration Panel
                Frame::NONE
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Konfigurasi Folder & Keamanan")
                                .size(15.0)
                                .strong()
                                .color(p.text_primary),
                        );
                        ui.add_space(6.0);

                        // Shared Directory Picker
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Folder Dibagikan:")
                                    .size(13.5)
                                    .color(p.text_secondary),
                            );
                            let edit = egui::TextEdit::singleline(&mut self.folder_input)
                                .desired_width(360.0);
                            ui.add(edit);

                            if ui
                                .add(
                                    egui::Button::new("Pilih Folder...")
                                        .min_size(Vec2::new(110.0, 32.0)),
                                )
                                .clicked()
                            {
                                if let Some(picked) = rfd::FileDialog::new().pick_folder() {
                                    self.folder_input = picked.display().to_string();
                                    let _ = self.sync_config_to_server();
                                    self.state.push_log(
                                        "KONFIG",
                                        format!("Folder diubah ke {}", self.folder_input),
                                    );
                                }
                            }
                        });

                        // Port & Password Row
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Port HTTP:")
                                    .size(13.5)
                                    .color(p.text_secondary),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.port_input)
                                    .desired_width(80.0),
                            );

                            ui.add_space(16.0);
                            if ui
                                .checkbox(&mut self.password_enabled, "Wajibkan Kata Sandi")
                                .changed()
                            {
                                let _ = self.sync_config_to_server();
                            }

                            if self.password_enabled {
                                let pw_edit = egui::TextEdit::singleline(&mut self.password_input)
                                    .password(!self.show_password)
                                    .hint_text("Kata sandi akses browser...")
                                    .desired_width(180.0);
                                if ui.add(pw_edit).changed() {
                                    let _ = self.sync_config_to_server();
                                }
                                ui.checkbox(&mut self.show_password, "Tampilkan");
                            }
                        });

                        ui.horizontal(|ui| {
                            if ui
                                .checkbox(
                                    &mut self.allow_delete,
                                    "Izinkan pengunjung browser menghapus berkas di dalam folder ini",
                                )
                                .changed()
                            {
                                let _ = self.sync_config_to_server();
                            }
                        });
                    });

                // Activity Log Panel
                Frame::NONE
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Catatan Aktivitas Server")
                                    .size(15.0)
                                    .strong()
                                    .color(p.text_primary),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new("Bersihkan Catatan")
                                                .min_size(Vec2::new(125.0, 28.0)),
                                        )
                                        .clicked()
                                    {
                                        if let Ok(mut logs) = self.state.logs.write() {
                                            logs.clear();
                                        }
                                    }
                                },
                            );
                        });
                        ui.add_space(6.0);

                        egui::ScrollArea::vertical()
                            .max_height(220.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if let Ok(logs) = self.state.logs.read() {
                                    if logs.is_empty() {
                                        ui.label(
                                            RichText::new(
                                                "Belum ada aktivitas. Buka URL jaringan di browser untuk mulai melihat atau mengunggah berkas.",
                                            )
                                            .size(13.0)
                                            .color(p.text_muted),
                                        );
                                    } else {
                                        for entry in logs.iter().rev() {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!("[{}]", entry.timestamp))
                                                        .size(12.5)
                                                        .color(p.text_muted),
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
                                                        .color(p.text_primary),
                                                );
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
            .with_inner_size([780.0, 560.0])
            .with_min_inner_size([620.0, 480.0])
            .with_icon(Arc::new(app_icon))
            .with_title("xshared: Berbagi Berkas Jaringan Lokal"),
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

    // Pure-Rust cross-platform Windows .ico and macOS .icns generation
    let ico_bytes = icon::render_windows_ico();
    std::fs::write(icons_dir.join("app-icon.ico"), &ico_bytes).map_err(|e| e.to_string())?;

    let icns_bytes = icon::render_apple_icns();
    std::fs::write(icons_dir.join("app-icon.icns"), &icns_bytes).map_err(|e| e.to_string())?;

    println!("Berhasil membuat aset ikon lintas platform (.svg, .png, .icns, .ico) di assets/icons/");
    Ok(())
}
