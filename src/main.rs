#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "gui")]
mod audio;
#[cfg(feature = "gui")]
mod desktop;
mod dlna;
mod icon;
mod server;
#[cfg(feature = "gui")]
mod tabler;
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

use serde::{Deserialize, Serialize};
use server::{run_http_server, AccessMode, ServerConfig, SharedServerState, VirtualMount};
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tunnel::{run_public_tunnel, TunnelProvider};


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

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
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
    tui: bool,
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
            "--tui" => {
                overrides.tui = true;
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
            Box::new(move |cc| Ok(Box::new(desktop::XSharedApp::new(cc, rt, state, cli_overrides)))),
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
