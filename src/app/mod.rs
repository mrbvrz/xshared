//! Desktop application: state, lifecycle and Cukup-themed views.


mod view;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;

use crate::config::*;
use crate::format::*;
use crate::server::*;
use crate::theme::*;
use crate::tunnel::{run_public_tunnel, TunnelProvider};
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use crate::tray;
use crate::{audio, dlna, icon};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HeroUrlMode {
    LanIp,
    Mdns,
    PublicTunnel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppLang {
    En,
    Id,
}

impl AppLang {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Id => "Indonesia",
        }
    }

    pub(crate) fn as_code(&self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Id => "id",
        }
    }

    pub(crate) fn from_code(s: &str) -> Self {
        if s.trim().eq_ignore_ascii_case("id") || s.trim().eq_ignore_ascii_case("indonesia") {
            Self::Id
        } else {
            Self::En
        }
    }
}

pub(crate) fn open_external_url(url: &str) {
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

pub(crate) struct XSharedDesktopApp {
    pub(crate) rt: Arc<Runtime>,
    pub(crate) state: Arc<SharedServerState>,
    pub(crate) config_path: Option<PathBuf>,
    pub(crate) app_icon_tex: egui::TextureHandle,
    pub(crate) blur_tex: Option<egui::TextureHandle>,
    pub(crate) vibrancy_active: bool,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(crate) tray: Option<tray::Tray>,
    pub(crate) was_modal_open: bool,
    pub(crate) was_logs_open: bool,
    pub(crate) lang: AppLang,
    pub(crate) mode: ColorMode,
    pub(crate) show_config_modal: bool,
    pub(crate) config_draft: Option<PendingConfigDraft>,
    pub(crate) show_about_modal: bool,
    pub(crate) show_quit_modal: bool,
    pub(crate) show_clipboard_modal: bool,
    pub(crate) show_clients_modal: bool,
    pub(crate) clipboard_input: String,
    pub(crate) clipboard_copied_until: Option<Instant>,
    pub(crate) allow_immediate_quit: bool,
    pub(crate) show_logs_window: bool,
    pub(crate) mount_paths: Vec<String>,
    pub(crate) port_input: String,
    pub(crate) password_enabled: bool,
    pub(crate) password_input: String,
    pub(crate) show_password: bool,
    pub(crate) access_mode: AccessMode,
    pub(crate) allow_delete: bool,
    pub(crate) trash_enabled: bool,
    pub(crate) upload_conflict: UploadConflict,
    pub(crate) speed_limit_enabled: bool,
    pub(crate) speed_limit_input: String,
    pub(crate) speed_limit_unit: SpeedUnit,
    pub(crate) dlna_enabled: bool,
    pub(crate) dlna_port_input: String,
    pub(crate) dlna_shutdown_tx: Option<oneshot::Sender<()>>,
    pub(crate) dlna_ssdp: Option<dlna::SsdpHandle>,
    pub(crate) selected_bind_ip: Option<String>,
    pub(crate) lan_ip: String,
    pub(crate) active_port: Option<u16>,
    pub(crate) has_ever_started: bool,
    pub(crate) started_at: Option<Instant>,
    pub(crate) shutdown_tx: Option<oneshot::Sender<()>>,
    pub(crate) tunnel_stop_tx: Option<oneshot::Sender<()>>,
    pub(crate) tunnel_enabled: bool,
    pub(crate) tunnel_provider: TunnelProvider,
    pub(crate) ngrok_authtoken_input: String,
    pub(crate) sound_enabled: bool,
    pub(crate) hero_url_mode: HeroUrlMode,
    pub(crate) prev_hero_url_mode: HeroUrlMode,
    pub(crate) status_error: Option<String>,
    pub(crate) copied_until: Option<Instant>,
    pub(crate) throughput_history: VecDeque<(f64, f64)>,
    pub(crate) last_history_sample_at: Instant,
    pub(crate) show_traffic_popover: bool,
    pub(crate) was_traffic_popover_open: bool,
}

pub(crate) type XSharedApp = XSharedDesktopApp;

impl XSharedDesktopApp {
    pub(crate) fn new(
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
                cfg.trash_enabled = p_cfg.trash_enabled;
                cfg.upload_conflict =
                    UploadConflict::from_code(&p_cfg.upload_conflict).unwrap_or_default();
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
            trash_enabled,
            upload_conflict,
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
                cfg.trash_enabled,
                cfg.upload_conflict,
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
            trash_enabled,
            upload_conflict,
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

    pub(crate) fn tr<'a>(&self, en: &'a str, id: &'a str) -> &'a str {
        match self.lang {
            AppLang::En => en,
            AppLang::Id => id,
        }
    }

    pub(crate) fn primary_folder(&self) -> String {
        self.mount_paths
            .first()
            .cloned()
            .unwrap_or_else(|| String::from("."))
    }

    pub(crate) fn create_config_draft(&self) -> PendingConfigDraft {
        PendingConfigDraft {
            mode: self.mode,
            lang: self.lang,
            mount_paths: self.mount_paths.clone(),
            port_input: self.port_input.clone(),
            password_enabled: self.password_enabled,
            password_input: self.password_input.clone(),
            show_password: self.show_password,
            allow_delete: self.allow_delete,
            trash_enabled: self.trash_enabled,
            upload_conflict: self.upload_conflict,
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

    pub(crate) fn apply_config_draft(&mut self, draft: PendingConfigDraft) {
        self.mode = draft.mode;
        self.lang = draft.lang;
        self.mount_paths = draft.mount_paths;
        self.port_input = draft.port_input;
        self.password_enabled = draft.password_enabled;
        self.password_input = draft.password_input;
        self.show_password = draft.show_password;
        self.allow_delete = draft.allow_delete;
        self.trash_enabled = draft.trash_enabled;
        self.upload_conflict = draft.upload_conflict;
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

    pub(crate) fn current_speed_limit_kbps(&self) -> u64 {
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

    pub(crate) fn persist_config(&self) {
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
            trash_enabled: self.trash_enabled,
            upload_conflict: self.upload_conflict.as_code().to_string(),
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

    pub(crate) fn start_dlna(&mut self) {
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

    pub(crate) fn stop_dlna(&mut self) {
        if let Some(tx) = self.dlna_shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.dlna_ssdp.take() {
            handle.stop();
        }
    }

    pub(crate) fn start_tunnel(&mut self, port: u16) {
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

    pub(crate) fn stop_tunnel(&mut self) {
        if let Some(tx) = self.tunnel_stop_tx.take() {
            let _ = tx.send(());
        }
        self.state.set_tunnel_state(None, None);
        if self.hero_url_mode == HeroUrlMode::PublicTunnel {
            self.hero_url_mode = HeroUrlMode::LanIp;
        }
    }

    pub(crate) fn sync_config_to_server(&mut self) -> Result<u16, String> {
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
            cfg.trash_enabled = self.trash_enabled;
            cfg.upload_conflict = self.upload_conflict;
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
    pub(crate) fn play_sound(&self, cue: audio::Cue) {
        audio::play(cue, self.sound_enabled);
    }

    pub(crate) fn start_server(&mut self) {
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

    pub(crate) fn stop_server(&mut self) {
        let was_running = self.shutdown_tx.is_some();
        self.stop_server_silent();
        if was_running {
            self.play_sound(audio::Cue::ServerStopped);
        }
    }

    /// Stops the server without a cue, used when restarting or quitting.
    pub(crate) fn stop_server_silent(&mut self) {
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
    pub(crate) fn request_close(&mut self, ctx: &egui::Context) {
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
    pub(crate) fn poll_tray(&mut self, ctx: &egui::Context) {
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

#[derive(Clone, PartialEq)]
pub(crate) struct PendingConfigDraft {
    mode: ColorMode,
    lang: AppLang,
    mount_paths: Vec<String>,
    port_input: String,
    password_enabled: bool,
    password_input: String,
    show_password: bool,
    allow_delete: bool,
    trash_enabled: bool,
    upload_conflict: UploadConflict,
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
