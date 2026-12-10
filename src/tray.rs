//! System tray / macOS menu bar icon.
//!
//! Events are polled from the eframe update loop instead of being forwarded
//! into the winit loop, so the same code works on macOS, Windows, and the
//! Linux StatusNotifierItem backend without an extra event loop.

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

pub enum TrayAction {
    OpenWindow,
    CopyLanUrl,
    CopyTunnelUrl,
    ToggleServer,
    Quit,
}

pub struct Tray {
    _icon: TrayIcon,
    open_item: MenuItem,
    copy_lan_item: MenuItem,
    copy_tunnel_item: MenuItem,
    start_stop_item: MenuItem,
    quit_item: MenuItem,
    last_state: Option<(bool, bool, bool)>,
}

impl Tray {
    /// Returns `None` when the desktop has no system tray host.
    pub fn install(rgba: Vec<u8>, size: u32) -> Option<Self> {
        let open_item = MenuItem::with_id("tray-open", "Open xshared", true, None);
        let copy_lan_item = MenuItem::with_id("tray-copy-lan", "Copy LAN URL", false, None);
        let copy_tunnel_item =
            MenuItem::with_id("tray-copy-tunnel", "Copy Public Tunnel URL", false, None);
        let start_stop_item = MenuItem::with_id("tray-start-stop", "Start Server", true, None);
        let quit_item = MenuItem::with_id("tray-quit", "Quit xshared", true, None);

        let menu = Menu::new();
        menu.append_items(&[
            &open_item,
            &PredefinedMenuItem::separator(),
            &copy_lan_item,
            &copy_tunnel_item,
            &PredefinedMenuItem::separator(),
            &start_stop_item,
            &PredefinedMenuItem::separator(),
            &quit_item,
        ])
        .ok()?;

        let icon = TrayIconBuilder::new()
            .with_id("xshared")
            .with_tooltip("xshared")
            .with_menu(Box::new(menu))
            .with_icon(Icon::from_rgba(rgba, size, size).ok()?)
            .build()
            .ok()?;

        Some(Self {
            _icon: icon,
            open_item,
            copy_lan_item,
            copy_tunnel_item,
            start_stop_item,
            quit_item,
            last_state: None,
        })
    }

    /// Rewrites labels and enabled state only when something changed.
    pub fn sync(&mut self, indonesian: bool, running: bool, tunnel_available: bool) {
        let state = (indonesian, running, tunnel_available);
        if self.last_state == Some(state) {
            return;
        }
        self.last_state = Some(state);

        let (open, copy_lan, copy_tunnel, start, stop, quit) = if indonesian {
            (
                "Buka xshared",
                "Salin URL LAN",
                "Salin URL Tunnel Publik",
                "Jalankan Server",
                "Hentikan Server",
                "Keluar xshared",
            )
        } else {
            (
                "Open xshared",
                "Copy LAN URL",
                "Copy Public Tunnel URL",
                "Start Server",
                "Stop Server",
                "Quit xshared",
            )
        };

        self.open_item.set_text(open);
        self.copy_lan_item.set_text(copy_lan);
        self.copy_tunnel_item.set_text(copy_tunnel);
        self.start_stop_item
            .set_text(if running { stop } else { start });
        self.quit_item.set_text(quit);
        self.copy_lan_item.set_enabled(running);
        self.copy_tunnel_item.set_enabled(running && tunnel_available);
    }

    pub fn poll(&self) -> Vec<TrayAction> {
        let mut actions = Vec::new();
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            let action = if &event.id == self.open_item.id() {
                Some(TrayAction::OpenWindow)
            } else if &event.id == self.copy_lan_item.id() {
                Some(TrayAction::CopyLanUrl)
            } else if &event.id == self.copy_tunnel_item.id() {
                Some(TrayAction::CopyTunnelUrl)
            } else if &event.id == self.start_stop_item.id() {
                Some(TrayAction::ToggleServer)
            } else if &event.id == self.quit_item.id() {
                Some(TrayAction::Quit)
            } else {
                None
            };
            if let Some(action) = action {
                actions.push(action);
            }
        }
        actions
    }
}
