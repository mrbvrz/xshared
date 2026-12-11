//! `eframe::App` glue plus the per-region paint methods.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke, Vec2};

use crate::format::*;
use crate::motion::*;
use crate::server::*;
use crate::tabler::tabler_icon;
use crate::theme::*;
use crate::tunnel::{find_binary_in_path, TunnelProvider};
use crate::widgets::*;
use crate::audio;

use super::{open_external_url, AppLang, HeroUrlMode, XSharedDesktopApp};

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
        self.paint_titlebar(ctx, &p);
        self.paint_status_bar(ctx, &p, &traffic);
        self.paint_board(ctx, &p);
        self.paint_traffic_popover(ctx, &p, &traffic);
        let ready_to_render_modals = self.paint_modal_backdrop(ctx, &p);
        self.paint_config_window(ctx, is_dark);
        self.paint_about_window(ctx, &p, ready_to_render_modals);
        self.paint_quit_window(ctx, &p, ready_to_render_modals);
        self.paint_clipboard_window(ctx, &p, ready_to_render_modals);
        self.paint_clients_window(ctx, &p, ready_to_render_modals);
        self.paint_logs_window(ctx, is_dark);
    }
}

impl XSharedDesktopApp {
    fn paint_titlebar(&mut self, ctx: &egui::Context, p: &CukupBoardPalette) {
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
    }
    fn paint_status_bar(
        &mut self,
        ctx: &egui::Context,
        p: &CukupBoardPalette,
        traffic: &TrafficSnapshot,
    ) {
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
    }
    fn paint_board(&mut self, ctx: &egui::Context, p: &CukupBoardPalette) {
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
    }
    fn paint_traffic_popover(
        &mut self,
        ctx: &egui::Context,
        p: &CukupBoardPalette,
        traffic: &TrafficSnapshot,
    ) {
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
    }
    fn paint_modal_backdrop(&mut self, ctx: &egui::Context, p: &CukupBoardPalette) -> bool {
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
        ready_to_render_modals
    }
    fn paint_config_window(&mut self, ctx: &egui::Context, is_dark: bool) {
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
            let active_mount_root = self
                .state
                .config
                .read()
                .ok()
                .and_then(|cfg| cfg.mounts.first().map(|m| m.path.clone()));
            let trash_items = active_mount_root
                .as_deref()
                .map(|root| crate::server::trash_entries(root))
                .unwrap_or_default();
            let mut trash_action: Option<(bool, String)> = None;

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

                            let lbl_trash = tr_cfg(
                                "Move deleted items to trash (restore later)",
                                "Pindahkan item terhapus ke Trash (bisa dipulihkan)",
                            );
                            board_checkbox(ui, &p, &mut draft.trash_enabled, lbl_trash);

                            ui.label(
                                RichText::new(tr_cfg(
                                    "Upload name conflicts",
                                    "Bentrok nama saat unggah",
                                ))
                                .size(12.0)
                                .strong()
                                .color(p.ink_soft),
                            );
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let policies = [
                                    (
                                        UploadConflict::Rename,
                                        "copy",
                                        tr_cfg("Auto-Rename", "Ganti Nama"),
                                    ),
                                    (
                                        UploadConflict::Overwrite,
                                        "replace",
                                        tr_cfg("Overwrite", "Timpa"),
                                    ),
                                    (
                                        UploadConflict::Skip,
                                        "player-skip-forward",
                                        tr_cfg("Skip", "Lewati"),
                                    ),
                                ];
                                for (policy, icon_name, label) in policies {
                                    let selected = draft.upload_conflict == policy;
                                    let bg = if selected { p.accent } else { p.tile_alt };
                                    let fg = if selected { p.accent_ink } else { p.ink };
                                    let resp = tile_button(ui, bg, 8, 4, |ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        tabler_icon(ui, icon_name, 12.0, fg);
                                        ui.label(
                                            RichText::new(label).size(11.0).strong().color(fg),
                                        );
                                    });
                                    if resp.clicked() && !selected {
                                        draft.upload_conflict = policy;
                                        audio::play(
                                            audio::Cue::ButtonClick,
                                            draft.sound_enabled,
                                        );
                                    }
                                }
                            });

                            if draft.trash_enabled && !trash_items.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(tr_cfg(
                                            "Trash (restore or empty)",
                                            "Trash (pulihkan atau kosongkan)",
                                        ))
                                        .size(12.0)
                                        .strong()
                                        .color(p.ink_soft),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let empty_resp =
                                                tile_button(ui, p.tile_alt, 8, 4, |ui| {
                                                    ui.spacing_mut().item_spacing.x = 4.0;
                                                    tabler_icon(ui, "trash", 12.0, p.ink);
                                                    ui.label(
                                                        RichText::new(tr_cfg(
                                                            "Empty Trash",
                                                            "Kosongkan Trash",
                                                        ))
                                                        .size(11.0)
                                                        .strong()
                                                        .color(p.ink),
                                                    );
                                                });
                                            if empty_resp.clicked() {
                                                trash_action = Some((true, String::new()));
                                                audio::play(
                                                    audio::Cue::ButtonClick,
                                                    draft.sound_enabled,
                                                );
                                            }
                                        },
                                    );
                                });
                                for item in &trash_items {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        tabler_icon(ui, "file", 12.0, p.ink_muted);
                                        ui.label(
                                            RichText::new(format!(
                                                "{} ({})",
                                                item.rel,
                                                format_bytes_compact(item.size)
                                            ))
                                            .size(11.0)
                                            .color(p.ink_soft),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let restore_resp =
                                                    tile_button(ui, p.tile_alt, 7, 3, |ui| {
                                                        ui.label(
                                                            RichText::new(tr_cfg(
                                                                "Restore",
                                                                "Pulihkan",
                                                            ))
                                                            .size(10.5)
                                                            .strong()
                                                            .color(p.accent),
                                                        );
                                                    });
                                                if restore_resp.clicked() {
                                                    trash_action =
                                                        Some((false, item.name.clone()));
                                                }
                                            },
                                        );
                                    });
                                }
                            }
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
            if let Some((empty_all, name)) = trash_action {
                if let Some(root) = active_mount_root.as_deref() {
                    if empty_all {
                        match crate::server::empty_trash_root(root) {
                            Ok(count) => {
                                self.state
                                    .push_log("TRASH", format!("Emptied trash ({} items)", count));
                            }
                            Err(e) => self
                                .state
                                .push_log("TRASH", format!("Failed to empty trash: {}", e)),
                        }
                    } else {
                        match crate::server::restore_trash_entry(root, &name) {
                            Ok((restored, _)) => self
                                .state
                                .push_log("TRASH", format!("Restored {}", restored)),
                            Err((_, message)) => self.state.push_log("TRASH", message),
                        }
                    }
                }
                self.state.broadcast_fs_change("restore", "");
            }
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
    }
    fn paint_about_window(
        &mut self,
        ctx: &egui::Context,
        p: &CukupBoardPalette,
        ready_to_render_modals: bool,
    ) {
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
    }
    fn paint_quit_window(
        &mut self,
        ctx: &egui::Context,
        p: &CukupBoardPalette,
        ready_to_render_modals: bool,
    ) {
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
    }
    fn paint_clipboard_window(
        &mut self,
        ctx: &egui::Context,
        p: &CukupBoardPalette,
        ready_to_render_modals: bool,
    ) {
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
    }
    fn paint_clients_window(
        &mut self,
        ctx: &egui::Context,
        p: &CukupBoardPalette,
        ready_to_render_modals: bool,
    ) {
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
    }
    fn paint_logs_window(&mut self, ctx: &egui::Context, is_dark: bool) {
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
