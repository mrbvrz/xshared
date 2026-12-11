#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "gui")]
mod audio;
#[cfg(feature = "gui")]
mod app;
#[cfg(feature = "gui")]
mod format;
#[cfg(feature = "gui")]
mod motion;
mod config;
mod dlna;
mod icon;
mod server;
#[cfg(feature = "gui")]
mod tabler;
#[cfg(feature = "gui")]
mod theme;
#[cfg(feature = "gui")]
mod widgets;
#[cfg(all(
    feature = "gui",
    any(target_os = "macos", target_os = "windows", target_os = "linux")
))]
mod tray;
#[cfg(feature = "tui")]
mod tui;
mod tunnel;

use std::path::PathBuf;
use std::sync::Arc;
#[cfg(feature = "gui")]
use std::time::Duration;

use config::{
    find_available_port, load_persisted_config, parse_cli_config, persisted_mount_paths,
    resolve_config_file_path,
};
use server::{run_http_server, AccessMode, SharedServerState, UploadConflict, VirtualMount};
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tunnel::run_public_tunnel;


fn main() {
    if let Err(message) = run() {
        eprintln!("xshared: {}", message);
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    #[cfg(feature = "gui")]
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
    #[cfg(not(feature = "gui"))]
    if std::env::args().any(|a| a == "--audio-probe") {
        println!("xshared audio probe: unavailable (built without the gui feature)");
        return Ok(());
    }
    if std::env::args().any(|a| a == "--generate-icons") {
        generate_icon_assets().expect("Failed to generate application icon assets");
        return Ok(());
    }
    let (mut config, headless, cli_overrides) = parse_cli_config();

    // A build without the desktop front end has nothing else to do, so start
    // the server instead of refusing to run.
    #[cfg(not(feature = "gui"))]
    let headless = headless || !cli_overrides.tui;

    if headless || cli_overrides.tui {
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
                config.trash_enabled = p_cfg.trash_enabled;
                config.upload_conflict =
                    UploadConflict::from_code(&p_cfg.upload_conflict).unwrap_or_default();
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
    let rt = Arc::new(Runtime::new().map_err(|e| e.to_string())?);

    if cli_overrides.tui {
        if headless {
            return Err("--tui and --headless cannot be combined".to_string());
        }
        #[cfg(feature = "tui")]
        return tui::run(
            state,
            rt,
            cli_overrides.tunnel_provider,
            cli_overrides.ngrok_authtoken,
        );
        #[cfg(not(feature = "tui"))]
        return Err("This build was compiled without the `tui` feature.".to_string());
    }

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

    #[cfg(feature = "gui")]
    {
        let icon_rgba = icon::render_mac_app_icon_rgba(256);
        let app_icon = eframe::egui::IconData {
            rgba: icon_rgba,
            width: 256,
            height: 256,
        };

        let native_options = eframe::NativeOptions {
            viewport: eframe::egui::ViewportBuilder::default()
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
            Box::new(move |cc| Ok(Box::new(app::XSharedApp::new(cc, rt, state, cli_overrides)))),
        )
        .map_err(|e| e.to_string())
    }

    #[cfg(not(feature = "gui"))]
    Ok(())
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
