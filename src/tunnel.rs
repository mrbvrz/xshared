use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::oneshot;

use crate::server::SharedServerState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelProvider {
    Cloudflared,
    Ngrok,
    Pinggy,
}

impl TunnelProvider {
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::Cloudflared => "cloudflared",
            Self::Ngrok => "ngrok",
            Self::Pinggy => "pinggy",
        }
    }

    pub fn from_code(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "ngrok" => Self::Ngrok,
            "pinggy" | "ssh" | "bore" => Self::Pinggy,
            _ => Self::Cloudflared,
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            Self::Cloudflared => "Cloudflare",
            Self::Ngrok => "ngrok",
            Self::Pinggy => "Pinggy SSH",
        }
    }

    pub fn binary_name(&self) -> &'static str {
        match self {
            Self::Cloudflared => "cloudflared",
            Self::Ngrok => "ngrok",
            Self::Pinggy => "ssh",
        }
    }

    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn install_hint(&self, is_id: bool) -> &'static str {
        match (self, is_id) {
            (Self::Cloudflared, false) => {
                "cloudflared not found. Install via 'brew install cloudflared' (macOS) or 'winget install Cloudflare.cloudflared' (Windows)."
            }
            (Self::Cloudflared, true) => {
                "cloudflared tidak ditemukan. Pasang dengan 'brew install cloudflared' (macOS) atau 'winget install Cloudflare.cloudflared' (Windows)."
            }
            (Self::Ngrok, false) => {
                "ngrok not found. Install via 'brew install ngrok' (macOS) or 'winget install Ngrok.Ngrok' (Windows)."
            }
            (Self::Ngrok, true) => {
                "ngrok tidak ditemukan. Pasang dengan 'brew install ngrok' (macOS) atau 'winget install Ngrok.Ngrok' (Windows)."
            }
            (Self::Pinggy, false) => {
                "OpenSSH client ('ssh') not found in PATH."
            }
            (Self::Pinggy, true) => {
                "Klien OpenSSH ('ssh') tidak ditemukan di PATH."
            }
        }
    }
}

pub fn find_binary_in_path(bin: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path_os) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_os) {
            candidates.push(dir);
        }
    }

    #[cfg(unix)]
    {
        for extra in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
            "/snap/bin",
        ] {
            let p = PathBuf::from(extra);
            if !candidates.contains(&p) {
                candidates.push(p);
            }
        }
    }

    for dir in candidates {
        let full = dir.join(bin);
        if is_executable_file(&full) {
            return Some(full);
        }
        #[cfg(windows)]
        {
            let full_exe = dir.join(format!("{}.exe", bin));
            if is_executable_file(&full_exe) {
                return Some(full_exe);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    if let Ok(meta) = std::fs::metadata(path) {
        meta.is_file()
    } else {
        false
    }
}

pub fn extract_public_tunnel_url(line: &str) -> Option<String> {
    for token in line.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '|'
            )
    }) {
        let trimmed = token
            .trim()
            .trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ')' | ']' | '/'));
        let Some(host_part) = trimmed.strip_prefix("https://") else {
            continue;
        };
        let host = host_part.split('/').next().unwrap_or("");
        if host.is_empty()
            || host.starts_with("127.0.0.1")
            || host.starts_with("localhost")
            || host.starts_with("0.0.0.0")
            || host.starts_with("192.168.")
            || host.starts_with("10.")
        {
            continue;
        }
        let is_tunnel_domain = (host.ends_with(".trycloudflare.com")
            && host != "api.trycloudflare.com"
            && host != "trycloudflare.com")
            || host.contains(".ngrok-free.")
            || host.contains(".ngrok.io")
            || host.contains(".ngrok.app")
            || host.contains(".pinggy.link")
            || host.contains(".pinggy.io")
            || host.contains(".a.free.pinggy.link");

        if is_tunnel_domain {
            return Some(format!("https://{}", host));
        }
    }
    None
}

pub async fn run_public_tunnel(
    provider: TunnelProvider,
    local_port: u16,
    ngrok_authtoken: Option<String>,
    state: Arc<SharedServerState>,
    mut stop_rx: oneshot::Receiver<()>,
) {
    let bin_name = provider.binary_name();
    let Some(bin_path) = find_binary_in_path(bin_name) else {
        state.set_tunnel_state(
            None,
            Some(format!("Missing '{}' binary", bin_name)),
        );
        state.push_log(
            "TUNNEL",
            format!(
                "Cannot start {} tunnel: '{}' executable not found in PATH",
                provider.short_label(),
                bin_name
            ),
        );
        return;
    };

    state.set_tunnel_state(
        None,
        Some(format!("Starting {}...", provider.short_label())),
    );

    let local_https = format!("https://127.0.0.1:{}", local_port);
    let mut cmd = Command::new(&bin_path);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(windows)]
    {
        #[allow(unused_imports)]
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    match provider {
        TunnelProvider::Cloudflared => {
            cmd.args([
                "tunnel",
                "--url",
                &local_https,
                "--no-tls-verify",
                "--no-autoupdate",
                "--protocol",
                "http2",
            ]);
        }
        TunnelProvider::Ngrok => {
            cmd.args(["http", &local_https, "--log", "stdout"]);
            if let Some(ref token) = ngrok_authtoken {
                let t = token.trim();
                if !t.is_empty() {
                    cmd.args(["--authtoken", t]);
                }
            }
        }
        TunnelProvider::Pinggy => {
            let forward_spec = format!("443:127.0.0.1:{}", local_port);
            cmd.args([
                "-p",
                "443",
                "-R",
                &forward_spec,
                "-o",
                "StrictHostKeyChecking=no",
                "-o",
                "UserKnownHostsFile=/dev/null",
                "-o",
                "ServerAliveInterval=30",
                "-T",
                "qr@a.pinggy.io",
            ]);
        }
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            state.set_tunnel_state(None, Some(format!("Failed to launch {}: {}", bin_name, e)));
            state.push_log("TUNNEL", format!("Failed to spawn {}: {}", bin_name, e));
            return;
        }
    };

    state.push_log(
        "TUNNEL",
        format!(
            "Spawned {} tunnel process for {}",
            provider.short_label(),
            local_https
        ),
    );

    let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel::<String>();

    if let Some(stdout) = child.stdout.take() {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(line);
            }
        });
    }

    if let Some(stderr) = child.stderr.take() {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(line);
            }
        });
    }
    drop(line_tx);

    let mut found_url = false;

    loop {
        tokio::select! {
            _ = &mut stop_rx => {
                let _ = child.kill().await;
                state.set_tunnel_state(None, None);
                state.push_log("TUNNEL", format!("Stopped {} public tunnel", provider.short_label()));
                return;
            }
            maybe_line = line_rx.recv() => {
                match maybe_line {
                    Some(line) => {
                        if !found_url {
                            if let Some(url) = extract_public_tunnel_url(&line) {
                                found_url = true;
                                state.set_tunnel_state(
                                    Some(url.clone()),
                                    Some(format!("{} active", provider.short_label())),
                                );
                                state.push_log(
                                    "TUNNEL",
                                    format!("Public tunnel active at {}", url),
                                );
                            }
                        }
                    }
                    None => {
                        let status_res = child.wait().await;
                        if !found_url {
                            let msg = match status_res {
                                Ok(st) => format!("{} exited ({})", provider.short_label(), st),
                                Err(e) => format!("{} exited: {}", provider.short_label(), e),
                            };
                            state.set_tunnel_state(None, Some(msg.clone()));
                            state.push_log("TUNNEL", msg);
                        } else {
                            state.set_tunnel_state(None, None);
                            state.push_log("TUNNEL", format!("{} tunnel disconnected", provider.short_label()));
                        }
                        return;
                    }
                }
            }
        }
    }
}
