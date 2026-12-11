//! Interactive terminal dashboard for SSH sessions and headless servers.
//!
//! Renders the same live data as the desktop hero card in **Cukup Kopi**
//! colors: URL switcher with a scannable Unicode QR code, throughput
//! sparkline, connected sessions with revoke/block actions, scrollable
//! activity logs and a shared scratchpad. Built with `ratatui` and `crossterm`
//! so a `--no-default-features --features tui` binary needs no GUI stack.

use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use qrcode::render::unicode::Dense1x2;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Paragraph, Row, Sparkline, Table, TableState, Wrap,
};
use ratatui::{Frame, Terminal};
use tokio::runtime::Runtime;
use tokio::sync::oneshot;

use crate::dlna;
use crate::server::{
    run_http_server, AccessMode, ConnectedClientDto, SharedServerState, TrafficSnapshot,
    UploadConflict,
};
use crate::tunnel::{run_public_tunnel, TunnelProvider};

// Cukup Kopi, the same palette as the desktop app.
const BG: Color = Color::Rgb(0x14, 0x12, 0x10);
const CARD: Color = Color::Rgb(0x1E, 0x1B, 0x18);
const ACCENT: Color = Color::Rgb(0xE0, 0x6D, 0x3B);
const INK: Color = Color::Rgb(0xF2, 0xED, 0xE6);
const MUTED: Color = Color::Rgb(0x9A, 0x90, 0x86);
const OK: Color = Color::Rgb(0x7F, 0xB5, 0x8A);
const WARN: Color = Color::Rgb(0xE6, 0xB4, 0x5E);

const SPARK_POINTS: usize = 60;
const TICK: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UrlMode {
    Lan,
    Mdns,
    Public,
}

impl UrlMode {
    fn next(self) -> Self {
        match self {
            Self::Lan => Self::Mdns,
            Self::Mdns => Self::Public,
            Self::Public => Self::Lan,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Lan => "LAN IP",
            Self::Mdns => ".local",
            Self::Public => "Public",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Sessions,
    Logs,
}

struct TuiApp {
    state: Arc<SharedServerState>,
    rt: Arc<Runtime>,
    running: bool,
    shutdown_tx: Option<oneshot::Sender<()>>,
    dlna_tx: Option<oneshot::Sender<()>>,
    dlna_ssdp: Option<dlna::SsdpHandle>,
    tunnel_tx: Option<oneshot::Sender<()>>,
    tunnel_provider: TunnelProvider,
    ngrok_token: Option<String>,
    url_mode: UrlMode,
    focus: Focus,
    session_index: usize,
    log_offset: usize,
    spark: VecDeque<u64>,
    traffic: TrafficSnapshot,
    clients: Vec<ConnectedClientDto>,
    scratchpad_open: bool,
    scratchpad_input: String,
    status: String,
    should_quit: bool,
    last_tick: Instant,
}

impl TuiApp {
    fn new(
        state: Arc<SharedServerState>,
        rt: Arc<Runtime>,
        tunnel_provider: TunnelProvider,
        ngrok_token: Option<String>,
    ) -> Self {
        let mut app = Self {
            state,
            rt,
            running: false,
            shutdown_tx: None,
            dlna_tx: None,
            dlna_ssdp: None,
            tunnel_tx: None,
            tunnel_provider,
            ngrok_token,
            url_mode: UrlMode::Lan,
            focus: Focus::Sessions,
            session_index: 0,
            log_offset: 0,
            spark: VecDeque::new(),
            traffic: TrafficSnapshot::default(),
            clients: Vec::new(),
            scratchpad_open: false,
            scratchpad_input: String::new(),
            status: "Press [s] to start, [q] to quit".to_string(),
            should_quit: false,
            last_tick: Instant::now(),
        };
        app.start_server();
        app
    }

    fn config(&self) -> crate::server::ServerConfig {
        self.state
            .config
            .read()
            .map(|cfg| cfg.clone())
            .unwrap_or_else(|_| crate::server::ServerConfig {
                mounts: Vec::new(),
                port: 8787,
                bind_ip: None,
                password: None,
                access_mode: AccessMode::ReadWrite,
                allow_delete: false,
                trash_enabled: false,
                upload_conflict: UploadConflict::Rename,
                speed_limit_kbps: 0,
                dlna_enabled: false,
                dlna_port: 8200,
            })
    }

    fn current_url(&self) -> String {
        let port = self.config().port;
        match self.url_mode {
            UrlMode::Lan => format!("https://{}:{}", self.state.advertised_ip(), port),
            UrlMode::Mdns => format!("https://xshared.local:{}", port),
            UrlMode::Public => self
                .state
                .get_tunnel_url()
                .unwrap_or_else(|| "tunnel not connected".to_string()),
        }
    }

    fn start_server(&mut self) {
        self.stop_server();
        let port = self.config().port;
        let (tx, rx) = oneshot::channel();
        let state = self.state.clone();
        self.rt.spawn(async move {
            if let Err(e) = run_http_server(state.clone(), port, rx).await {
                state.push_log("ERROR", e);
            }
        });
        self.shutdown_tx = Some(tx);
        self.running = true;
        self.state
            .push_log("SERVER", format!("HTTPS server listening on port {}", port));
        self.start_dlna();
        self.status = format!("Server started on port {}", port);
    }

    fn stop_server(&mut self) {
        self.stop_dlna();
        self.stop_tunnel();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
            self.state.push_log("SERVER", "HTTPS server stopped");
        }
        self.running = false;
    }

    fn start_dlna(&mut self) {
        self.stop_dlna();
        let cfg = self.config();
        if !cfg.dlna_enabled || cfg.access_mode == AccessMode::DropBox {
            return;
        }
        let (tx, rx) = oneshot::channel();
        self.dlna_tx = Some(tx);
        let state = self.state.clone();
        self.rt.spawn(async move {
            if let Err(e) = dlna::run_http_server(state.clone(), cfg.dlna_port, rx).await {
                state.push_log("DLNA", e);
            }
        });
        self.dlna_ssdp = dlna::spawn_ssdp(self.state.clone());
    }

    fn stop_dlna(&mut self) {
        if let Some(tx) = self.dlna_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.dlna_ssdp.take() {
            handle.stop();
        }
    }

    fn stop_tunnel(&mut self) {
        if let Some(tx) = self.tunnel_tx.take() {
            let _ = tx.send(());
            self.state
                .set_tunnel_state(None, Some("Tunnel stopped".to_string()));
        }
    }

    fn toggle_tunnel(&mut self) {
        if self.tunnel_tx.is_some() {
            self.stop_tunnel();
            self.status = "Public tunnel stopped".to_string();
            return;
        }
        let port = self.config().port;
        let (tx, rx) = oneshot::channel();
        self.tunnel_tx = Some(tx);
        let state = self.state.clone();
        let provider = self.tunnel_provider;
        let token = self.ngrok_token.clone();
        self.rt.spawn(async move {
            run_public_tunnel(provider, port, token, state, rx).await;
        });
        self.status = "Starting public tunnel...".to_string();
    }

    fn cycle_access_mode(&mut self) {
        let next = match self.config().access_mode {
            AccessMode::ReadWrite => AccessMode::ReadOnly,
            AccessMode::ReadOnly => AccessMode::DropBox,
            AccessMode::DropBox => AccessMode::ReadWrite,
        };
        if let Ok(mut cfg) = self.state.config.write() {
            cfg.access_mode = next;
        }
        self.state.broadcast_fs_change("access_mode", "");
        self.state
            .push_log("ACCESS", format!("Access mode set to {}", next.as_code()));
        self.status = format!("Access mode: {}", next.as_code());
        // Drop-Box has no read path, so the DLNA listener must follow.
        self.start_dlna();
    }

    fn cycle_url(&mut self) {
        self.url_mode = self.url_mode.next();
        self.status = format!("URL: {}", self.current_url());
    }

    fn revoke_selected(&mut self, block: bool) {
        let Some(client) = self.clients.get(self.session_index) else {
            self.status = "No session selected".to_string();
            return;
        };
        let client_id = client.client_id.clone();
        let device = client.device_label.clone();
        if self.state.revoke_client(&client_id, block) {
            self.status = if block {
                format!("Blocked {}", device)
            } else {
                format!("Revoked {}", device)
            };
        } else {
            self.status = "Session already gone".to_string();
        }
        self.refresh();
    }

    fn unblock_selected(&mut self) {
        let Some(client) = self.clients.get(self.session_index) else {
            return;
        };
        if !client.blocked {
            self.status = "Selected session is not blocked".to_string();
            return;
        }
        self.state.unblock_client_ip(&client.ip);
        self.status = format!("Unblocked {}", client.ip);
        self.refresh();
    }

    fn refresh(&mut self) {
        self.clients = self.state.snapshot_clients();
        if self.session_index >= self.clients.len() {
            self.session_index = self.clients.len().saturating_sub(1);
        }
    }

    fn tick(&mut self) {
        self.traffic = self.state.sample_traffic();
        self.refresh();
        if self.last_tick.elapsed() >= Duration::from_secs(1) {
            self.spark
                .push_back(self.traffic.down_kbps.max(0.0).min(u64::MAX as f64) as u64);
            while self.spark.len() > SPARK_POINTS {
                self.spark.pop_front();
            }
            self.last_tick = Instant::now();
        }
    }

    fn on_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }
        if self.scratchpad_open {
            self.on_scratchpad_key(key);
            return;
        }
        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('s') => {
                if self.running {
                    self.stop_server();
                    self.status = "Server stopped".to_string();
                } else {
                    self.start_server();
                }
            }
            KeyCode::Char('m') => self.cycle_access_mode(),
            KeyCode::Char('t') => self.toggle_tunnel(),
            KeyCode::Char('c') => {
                self.scratchpad_open = true;
                self.scratchpad_input = self.state.get_clipboard_snapshot().0;
            }
            KeyCode::Char('u') => self.cycle_url(),
            KeyCode::Char('x') => self.revoke_selected(false),
            KeyCode::Char('b') => self.revoke_selected(true),
            KeyCode::Char('U') => self.unblock_selected(),
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Focus::Sessions => Focus::Logs,
                    Focus::Logs => Focus::Sessions,
                };
            }
            KeyCode::Up => match self.focus {
                Focus::Sessions => {
                    self.session_index = self.session_index.saturating_sub(1);
                }
                Focus::Logs => self.log_offset = self.log_offset.saturating_add(1),
            },
            KeyCode::Down => match self.focus {
                Focus::Sessions => {
                    if self.session_index + 1 < self.clients.len() {
                        self.session_index += 1;
                    }
                }
                Focus::Logs => self.log_offset = self.log_offset.saturating_sub(1),
            },
            KeyCode::PageUp => self.log_offset = self.log_offset.saturating_add(10),
            KeyCode::PageDown => self.log_offset = self.log_offset.saturating_sub(10),
            KeyCode::Home => self.log_offset = self.log_offset.saturating_add(1000),
            KeyCode::End => self.log_offset = 0,
            _ => {}
        }
        if self.focus == Focus::Sessions {
            self.log_offset = 0;
        }
    }

    fn on_scratchpad_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.scratchpad_open = false,
            KeyCode::Enter => {
                self.state.update_clipboard_text(&self.scratchpad_input);
                self.scratchpad_open = false;
                self.status = "Scratchpad updated".to_string();
            }
            KeyCode::Backspace => {
                self.scratchpad_input.pop();
            }
            KeyCode::Char(ch) => self.scratchpad_input.push(ch),
            _ => {}
        }
    }
}

/// Runs the dashboard until `q` or Ctrl-C. Restores the terminal on exit.
pub fn run(
    state: Arc<SharedServerState>,
    rt: Arc<Runtime>,
    tunnel_provider: Option<TunnelProvider>,
    ngrok_token: Option<String>,
) -> Result<(), String> {
    enable_raw_mode().map_err(|e| format!("Failed to enable raw mode: {}", e))?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)
        .map_err(|e| format!("Failed to enter the alternate screen: {}", e))?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))
        .map_err(|e| format!("Failed to create the terminal: {}", e))?;

    let mut app = TuiApp::new(
        state.clone(),
        rt.clone(),
        tunnel_provider.unwrap_or(TunnelProvider::Cloudflared),
        ngrok_token,
    );

    let result = event_loop(&mut terminal, &mut app);

    app.stop_server();
    let _ = app.stop_tunnel();
    disable_raw_mode().ok();
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    let _ = terminal.show_cursor();
    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut TuiApp,
) -> Result<(), String> {
    loop {
        terminal
            .draw(|frame| ui(frame, app))
            .map_err(|e| format!("Failed to draw: {}", e))?;
        if app.should_quit {
            return Ok(());
        }
        if event::poll(TICK).map_err(|e| format!("Failed to poll input: {}", e))? {
            if let Event::Key(key) = event::read().map_err(|e| format!("Failed to read input: {}", e))?
            {
                if key.kind == KeyEventKind::Press {
                    app.on_key(key);
                }
            }
        }
        app.tick();
    }
}

fn ui(frame: &mut Frame, app: &TuiApp) {
    let area = frame.area();
    frame.render_widget(Block::default().style(Style::default().bg(BG)), area);
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(6),
        Constraint::Length(3),
    ])
    .areas(area);

    render_header(frame, header, app);
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(58), Constraint::Min(30)]).areas(body);
    let [url_panel, stats_panel, sessions_panel] =
        Layout::vertical([Constraint::Length(7), Constraint::Length(6), Constraint::Min(5)])
            .areas(left);
    render_url(frame, url_panel, app);
    render_stats(frame, stats_panel, app);
    render_sessions(frame, sessions_panel, app);

    let qr_height = if body.height >= 30 { 17 } else { 0 };
    let [qr_area, logs_area] =
        Layout::vertical([Constraint::Length(qr_height), Constraint::Min(4)]).areas(right);
    if qr_height > 0 {
        render_qr(frame, qr_area, app);
    }
    render_logs(frame, logs_area, app);
    render_footer(frame, footer, app);

    if app.scratchpad_open {
        render_scratchpad(frame, area, app);
    }
}

fn panel(title: &str) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(CARD))
        .style(Style::default().bg(BG))
        .title(Span::styled(
            format!(" {} ", title),
            Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
        ))
}

fn render_header(frame: &mut Frame, area: Rect, app: &TuiApp) {
    let cfg = app.config();
    let (status_text, status_color) = if app.running {
        ("RUNNING", OK)
    } else {
        ("STOPPED", WARN)
    };
    let tunnel = if app.tunnel_tx.is_some() {
        match app.state.get_tunnel_url() {
            Some(url) => Span::styled(url, Style::default().fg(ACCENT)),
            None => Span::styled("tunnel starting...", Style::default().fg(WARN)),
        }
    } else {
        Span::styled("tunnel off", Style::default().fg(MUTED))
    };
    let line = Line::from(vec![
        Span::styled(
            " xshared ",
            Style::default()
                .fg(ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("v{}  ", env!("CARGO_PKG_VERSION")),
            Style::default().fg(MUTED),
        ),
        Span::styled(status_text, Style::default().fg(status_color)),
        Span::styled("  mode ", Style::default().fg(MUTED)),
        Span::styled(
            cfg.access_mode.as_code(),
            Style::default().fg(INK).add_modifier(Modifier::BOLD),
        ),
        Span::styled("  visitors ", Style::default().fg(MUTED)),
        Span::styled(
            app.traffic.connected_visitors.to_string(),
            Style::default().fg(INK),
        ),
        Span::styled("  ", Style::default()),
        tunnel,
    ]);
    frame.render_widget(Paragraph::new(line).block(panel("server")), area);
}

fn render_url(frame: &mut Frame, area: Rect, app: &TuiApp) {
    let line = Line::from(vec![Span::styled(
        app.current_url(),
        Style::default().fg(INK).add_modifier(Modifier::BOLD),
    )]);
    let line2 = Line::from(vec![
        Span::styled("mDNS ", Style::default().fg(MUTED)),
        Span::styled(
            format!("https://xshared.local:{}", app.config().port),
            Style::default().fg(INK),
        ),
    ]);
    let line3 = Line::from(vec![Span::styled(
        "[u] switch URL   <LAN IP / .local / Public>",
        Style::default().fg(MUTED),
    )]);
    frame.render_widget(
        Paragraph::new(vec![line, line2, line3])
            .block(panel(&format!("address ({})", app.url_mode.label())))
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn render_stats(frame: &mut Frame, area: Rect, app: &TuiApp) {
    let traffic = &app.traffic;
    let line = Line::from(vec![
        Span::styled("down ", Style::default().fg(MUTED)),
        Span::styled(
            format!("{}/s", format_rate(traffic.down_kbps)),
            Style::default().fg(OK),
        ),
        Span::styled("  up ", Style::default().fg(MUTED)),
        Span::styled(
            format!("{}/s", format_rate(traffic.up_kbps)),
            Style::default().fg(ACCENT),
        ),
        Span::styled("  limit ", Style::default().fg(MUTED)),
        Span::styled(
            if traffic.speed_limit_kbps == 0 {
                "off".to_string()
            } else {
                format!("{} KB/s", traffic.speed_limit_kbps)
            },
            Style::default().fg(INK),
        ),
    ]);
    let line2 = Line::from(vec![
        Span::styled("total ", Style::default().fg(MUTED)),
        Span::styled(
            format!(
                "{} down / {} up",
                format_bytes(traffic.total_down_bytes),
                format_bytes(traffic.total_up_bytes)
            ),
            Style::default().fg(INK),
        ),
        Span::styled("  disk ", Style::default().fg(MUTED)),
        Span::styled(
            traffic
                .free_disk_bytes
                .map(format_bytes)
                .unwrap_or_else(|| "-".to_string()),
            Style::default().fg(INK),
        ),
    ]);
    let inner = panel("throughput");
    let block_area = inner.inner(area);
    frame.render_widget(inner, area);
    let [text_area, spark_area] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(block_area);
    frame.render_widget(Paragraph::new(vec![line, line2]), text_area);
    let data: Vec<u64> = app.spark.iter().copied().collect();
    frame.render_widget(
        Sparkline::default()
            .data(&data)
            .style(Style::default().fg(ACCENT)),
        spark_area,
    );
}

fn render_sessions(frame: &mut Frame, area: Rect, app: &TuiApp) {
    let focus_style = if app.focus == Focus::Sessions {
        Style::default().fg(ACCENT)
    } else {
        Style::default().fg(MUTED)
    };
    let block = panel("sessions")
        .border_style(Style::default().fg(CARD))
        .title(Span::styled(
            " sessions ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ));
    let header = Row::new(vec!["device", "ip", "up", "down", ""]).style(
        Style::default()
            .fg(MUTED)
            .add_modifier(Modifier::BOLD),
    );
    let rows: Vec<Row> = app
        .clients
        .iter()
        .map(|client| {
            let state = if client.blocked {
                Span::styled("blocked", Style::default().fg(WARN))
            } else if client.sse_active {
                Span::styled("live", Style::default().fg(OK))
            } else {
                Span::styled("", Style::default())
            };
            Row::new(vec![
                Cell::from(client.device_label.clone()),
                Cell::from(client.ip.clone()),
                Cell::from(format_bytes(client.uploaded_bytes)),
                Cell::from(format_bytes(client.downloaded_bytes)),
                Cell::from(state),
            ])
            .style(Style::default().fg(INK))
        })
        .collect();
    let table = Table::new(
        rows,
        [
            Constraint::Min(14),
            Constraint::Length(16),
            Constraint::Length(9),
            Constraint::Length(9),
            Constraint::Length(8),
        ],
    )
    .header(header)
    .block(block.title_bottom(Span::styled(
        "[x] revoke  [b] block  [U] unblock  [tab] focus",
        focus_style,
    )))
    .row_highlight_style(Style::default().bg(CARD).fg(ACCENT));

    let mut state = TableState::default();
    if !app.clients.is_empty() {
        state.select(Some(app.session_index.min(app.clients.len() - 1)));
    }
    frame.render_stateful_widget(table, area, &mut state);
}

fn render_logs(frame: &mut Frame, area: Rect, app: &TuiApp) {
    let logs = match app.state.logs.read() {
        Ok(logs) => logs,
        Err(_) => return,
    };
    let height = area.height.saturating_sub(2) as usize;
    let total = logs.len();
    let end = total.saturating_sub(app.log_offset);
    let start = end.saturating_sub(height.max(1));

    let lines: Vec<Line> = logs[start..end]
        .iter()
        .map(|entry| {
            Line::from(vec![
                Span::styled(
                    format!("{} ", entry.timestamp),
                    Style::default().fg(MUTED),
                ),
                Span::styled(
                    format!("{:<8}", truncate(&entry.action, 8)),
                    Style::default().fg(ACCENT),
                ),
                Span::styled(entry.detail.clone(), Style::default().fg(INK)),
            ])
        })
        .collect();
    let focus_style = if app.focus == Focus::Logs {
        Style::default().fg(ACCENT)
    } else {
        Style::default().fg(MUTED)
    };
    frame.render_widget(
        Paragraph::new(lines).block(
            panel("activity")
                .title_bottom(Span::styled("↑↓ / PgUp / PgDn / End", focus_style)),
        ),
        area,
    );
}

fn render_qr(frame: &mut Frame, area: Rect, app: &TuiApp) {
    let url = app.current_url();
    let lines: Vec<Line> = if url.starts_with("https://") {
        unicode_qr(&url)
            .into_iter()
            .map(|line| Line::from(Span::styled(line, Style::default().fg(Color::Black))))
            .collect()
    } else {
        vec![Line::from(Span::styled(
            "Start a public tunnel to show its QR",
            Style::default().fg(MUTED),
        ))]
    };
    frame.render_widget(
        Paragraph::new(lines)
            .block(panel("scan to connect").style(Style::default().bg(Color::White)))
            .style(Style::default().fg(Color::Black).bg(Color::White)),
        area,
    );
}

fn render_footer(frame: &mut Frame, area: Rect, app: &TuiApp) {
    let keys = Line::from(vec![
        Span::styled("[s]", Style::default().fg(ACCENT)),
        Span::styled(" start/stop  ", Style::default().fg(MUTED)),
        Span::styled("[m]", Style::default().fg(ACCENT)),
        Span::styled(" mode  ", Style::default().fg(MUTED)),
        Span::styled("[t]", Style::default().fg(ACCENT)),
        Span::styled(" tunnel  ", Style::default().fg(MUTED)),
        Span::styled("[c]", Style::default().fg(ACCENT)),
        Span::styled(" scratchpad  ", Style::default().fg(MUTED)),
        Span::styled("[u]", Style::default().fg(ACCENT)),
        Span::styled(" url  ", Style::default().fg(MUTED)),
        Span::styled("[q]", Style::default().fg(ACCENT)),
        Span::styled(" quit", Style::default().fg(MUTED)),
    ]);
    let status = Line::from(Span::styled(
        format!(" {}", app.status),
        Style::default().fg(INK),
    ));
    frame.render_widget(Paragraph::new(vec![keys, status]).block(panel("keys")), area);
}

fn render_scratchpad(frame: &mut Frame, area: Rect, app: &TuiApp) {
    let width = area.width.saturating_sub(8).min(80);
    let height = 9.min(area.height);
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(ratatui::widgets::Clear, popup);
    let text = vec![
        Line::from(Span::styled(
            app.scratchpad_input.clone(),
            Style::default().fg(INK),
        )),
        Line::from(Span::styled(
            "Enter saves, Esc cancels",
            Style::default().fg(MUTED),
        )),
    ];
    frame.render_widget(
        Paragraph::new(text)
            .block(panel("LAN scratchpad").style(Style::default().bg(CARD)))
            .wrap(Wrap { trim: false }),
        popup,
    );
}

fn unicode_qr(content: &str) -> Vec<String> {
    match qrcode::QrCode::new(content.as_bytes()) {
        Ok(code) => code
            .render::<Dense1x2>()
            .module_dimensions(1, 1)
            .quiet_zone(true)
            .build()
            .lines()
            .map(|line| line.to_string())
            .collect(),
        Err(_) => vec!["QR unavailable".to_string()],
    }
}

fn format_rate(kbps: f64) -> String {
    if kbps >= 1024.0 {
        format!("{:.1} MB", kbps / 1024.0)
    } else if kbps >= 1.0 {
        format!("{:.0} KB", kbps)
    } else {
        "0 KB".to_string()
    }
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

fn truncate(raw: &str, max: usize) -> String {
    if raw.chars().count() <= max {
        raw.to_string()
    } else {
        raw.chars().take(max).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_modes_cycle_back_to_lan() {
        assert_eq!(UrlMode::Lan.next(), UrlMode::Mdns);
        assert_eq!(UrlMode::Mdns.next(), UrlMode::Public);
        assert_eq!(UrlMode::Public.next(), UrlMode::Lan);
    }

    #[test]
    fn qr_code_renders_monospace_lines() {
        let lines = unicode_qr("https://192.168.1.5:8787");
        assert!(lines.len() > 10);
        assert!(lines.iter().all(|line| line.chars().count() > 10));
    }

    #[test]
    fn byte_formats_cover_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn truncate_keeps_short_labels() {
        assert_eq!(truncate("SERVER", 8), "SERVER");
        assert_eq!(truncate("CONNECTED", 4), "CONN");
    }
}
