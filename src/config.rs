//! Shared configuration model: persistence, CLI parsing and helpers that the
//! desktop, TUI and headless entry points all use.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::server::{AccessMode, ServerConfig, UploadConflict, VirtualMount};
use crate::tunnel::TunnelProvider;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct PersistedAppConfig {
    pub(crate) shared_dir: PathBuf,
    /// Additional virtual folder mounts. `shared_dir` stays the primary mount
    /// so configs written by older builds keep loading.
    #[serde(default)]
    pub(crate) mounts: Vec<PathBuf>,
    pub(crate) port: u16,
    #[serde(default)]
    pub(crate) bind_ip: Option<String>,
    pub(crate) theme_mode: String,
    pub(crate) language: String,
    #[serde(default = "default_access_mode")]
    pub(crate) access_mode: String,
    pub(crate) allow_delete: bool,
    /// Soft-delete into `.xshared-trash` instead of unlinking.
    #[serde(default)]
    pub(crate) trash_enabled: bool,
    /// `rename`, `overwrite` or `skip` for upload filename clashes.
    #[serde(default = "default_upload_conflict")]
    pub(crate) upload_conflict: String,
    pub(crate) speed_limit_kbps: u64,
    #[serde(default)]
    pub(crate) dlna_enabled: bool,
    #[serde(default = "default_dlna_port")]
    pub(crate) dlna_port: u16,
    #[serde(default)]
    pub(crate) tunnel_enabled: bool,
    #[serde(default = "default_tunnel_provider")]
    pub(crate) tunnel_provider: String,
    #[serde(default)]
    pub(crate) ngrok_authtoken: String,
    #[serde(default = "default_sound_enabled")]
    pub(crate) sound_enabled: bool,
}

pub(crate) fn default_access_mode() -> String {
    "read_write".to_string()
}

pub(crate) fn default_upload_conflict() -> String {
    "rename".to_string()
}

pub(crate) fn default_tunnel_provider() -> String {
    "cloudflared".to_string()
}

pub(crate) fn default_sound_enabled() -> bool {
    true
}

pub(crate) fn default_dlna_port() -> u16 {
    8200
}

pub(crate) fn resolve_config_file_path(portable_flag: bool) -> Option<PathBuf> {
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

pub(crate) fn load_persisted_config(path: &PathBuf) -> Option<PersistedAppConfig> {
    let content = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<PersistedAppConfig>(&content).ok()
}

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub(crate) fn save_persisted_config(path: &PathBuf, cfg: &PersistedAppConfig) -> Result<(), String> {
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
pub(crate) fn persisted_mount_paths(cfg: &PersistedAppConfig) -> Vec<PathBuf> {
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

pub(crate) fn find_available_port(preferred: u16) -> u16 {
    for p in preferred..=preferred.saturating_add(100) {
        if std::net::TcpListener::bind(("0.0.0.0", p)).is_ok() {
            return p;
        }
    }
    preferred
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CliOverrides {
    pub(crate) portable_config: bool,
    pub(crate) tui: bool,
    pub(crate) shared_dir: Option<PathBuf>,
    pub(crate) port: Option<u16>,
    pub(crate) bind_ip: Option<String>,
    pub(crate) access_mode: Option<AccessMode>,
    pub(crate) allow_delete: bool,
    pub(crate) speed_limit_kbps: Option<u64>,
    pub(crate) dlna_enabled: Option<bool>,
    pub(crate) dlna_port: Option<u16>,
    pub(crate) tunnel_provider: Option<TunnelProvider>,
    pub(crate) ngrok_authtoken: Option<String>,
}

pub(crate) fn parse_cli_config() -> (ServerConfig, bool, CliOverrides) {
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
        trash_enabled: false,
        upload_conflict: UploadConflict::Rename,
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
