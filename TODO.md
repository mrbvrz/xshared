# Roadmap & TODO List (`xshared`)

This document tracks completed releases, locked milestone scopes, per-feature PR branch breakdowns, and long-term architectural plans for **xshared**.

---

## Completed Milestones

### Milestone 0: `v0.1.0` (Released)
- [x] Single-file portable Rust desktop GUI (`eframe` / `egui`) & embedded HTTPS/TLS server (`axum` + `hyper` + `rustls` + `rcgen`) with automatic HTTP-to-HTTPS redirect (`307`).
- [x] **Cukup Themes** (`Cukup Kopi` dark & `Cukup Terang` light), **Uncut Sans** variable font, and official **Tabler Icons** embedded at compile time.
- [x] Full-width mobile-first web app with In-App Media/Document Preview Modal (PDF, Image zoom, Audio player, Video, Text/Code), Google-Drive-style In-App Transfer Tray, and Multi-Select batch operations.
- [x] Full security hardening (`SEC-01` through `SEC-05`): stored-XSS sandbox, `symlink_metadata` traversal protection, constant-time auth, and partial upload cleanup.

### Milestone 1: `v0.2.0` (Released)
- [x] **Fixed App-Shell Layout (`100dvh`)** with anchored header/toolbar/status bar and dedicated internal scrollable file/folder viewport (`PR #2`).
- [x] **Switchable `List View` & `Tile Grid View` Toggle** with `localStorage` persistence and on-demand thumbnail endpoint `GET /api/thumb` (`PR #4`).
- [x] **Spring-Physics UI Choreography (Framer Motion Style)** in web app (CSS spring curves + View Transitions API) and desktop app (second-order spring-damper solver in `egui`) (`PR #3`, `PR #4`).
- [x] **Global Window Drag-and-Drop Overlay & Recursive Folder Upload** (`webkitGetAsEntry` / `webkitdirectory`) with unified outbound upload queue in the Transfer Tray (`PR #5`).
- [x] **Real-Time Connected Visitors Counter & Live Directory Auto-Sync (`GET /api/events`)** via Server-Sent Events (`PR #7`).
- [x] **Live 60-Second Upload & Download Throughput Sparkline Charts** & expandable traffic monitor popover card (`PR #6`).
- [x] **HTTP Byte-Range Support (`206 Partial Content` & `416`)** and **Zero-RAM-Buffer Streaming ZIP Generation** (`PR #1`).
- [x] **Instant LAN Clipboard & Bidirectional Text Scratchpad (`GET/POST /api/clipboard`)** (`PR #8`).
- [x] **Configuration Persistence (`config.json` / `xshared.json`) & Available Host Disk Space Indicator (`507 Insufficient Storage` guard)** (`PR #3`, `PR #8`).
- [x] **Desktop UX Refinements**: Initial `HTTPS Server Not Started` launch state, distinct `Stopped` state, clean inactive status bar, and decluttered 450px telemetry footer (`PR #9`, `PR #10`, `PR #11`, `PR #12`).

---

### Milestone 2: `v0.3.0` (Released)
- [x] **One-Click Public Tunneling Integration (`PR #14`, `PR #19`)**: Async `TunnelManager` supporting Cloudflare Quick Tunnels (`cloudflared --protocol http2`), `ngrok`, and Pinggy SSH, plus animated `LAN IP` / `.local` / `Public` URL & QR switcher in desktop Hero Card and web QR modal.
- [x] **Granular Permission Modes & Access Presets (`PR #15`)**: `Read / Write`, `Read-Only`, and `Drop-Box (Upload-Only)` modes with strict HTTP `403` enforcement, `--access-mode` / `--read-only` / `--drop-box` CLI flags, and real-time SSE web UI adaptation.
- [x] **Connected Devices & Client Session Inspector (`PR #16`, `PR #21`)**: Real-time client registry (`User-Agent` device/browser parsing, per-client upload/download telemetry), full-width Connected Devices modal, one-click `Revoke / Block`, and styled HTTP `403` **Access Blocked** web page + live SSE overlay.
- [x] **Network Interface Selector, ZeroConf mDNS (`xshared.local`) & Persistent Local Root CA (`PR #17`, `PR #19`, `PR #20`, `PR #21`)**: IPv4 adapter selector (`Auto IP` prioritizing physical LAN over VPN), native Bonjour `/usr/bin/dns-sd -P` on macOS (`mdns-sd` filtered on Linux/Windows), persisted `root-ca.pem` / `root-ca-key.pem`, and one-click `Root CA (.crt)` + iOS/macOS `.mobileconfig` downloads.
- [x] **Native OS Vibrancy & Separate Settings/Logs Windows (`PR #19`, `PR #20`, `PR #21`)**: Frameless, draggable, translucent `NSVisualEffectView` (macOS) / Acrylic (Windows) across Main, Settings, and Activity Logs windows, plus staged `PendingConfigDraft` in Settings until **Save & Apply** is clicked.

---

## Next Up: Milestone 3 (`v0.4.0`) - In-App File Operations, Rich Preview, Expiring Share Links & Keyboard UX

Target integration branch: `v0.4.0` (branched from `main` after `v0.3.0` release).
All new endpoints MUST respect `AccessMode` (`read_write`, `read_only`, `drop_box`), `is_ip_blocked`, `resolve_safe_path`, and `symlink_metadata` security invariants.

### 1. Modern Sidebar Web App Architecture (`feat/v0.4.0-modern-sidebar-layout`)
- [x] **Collapsible Modern Sidebar App-Shell (`assets/index.html`)**:
  - Upgrade the `100dvh` web shell from a single top-header layout into a modern 2-column **Sidebar Web App** (collapsible desktop rail `250px <-> 68px` with `localStorage` persistence, and responsive off-canvas slide-over drawer on mobile `< 768px`).
  - **Sidebar Navigation & Status**: Brand header (`xshared` + root folder name), quick navigation links (**All Files**, **Quick Filters** by Images/Videos/Audio/Docs, **LAN Scratchpad**, **Active Share Links**), host disk space indicator bar, active `AccessMode` badge + live `N connected` status, and quick **QR Code**, **Settings**, and **Logout** controls.
  - **Streamlined Main Workspace**: Clean top workspace bar with breadcrumb trail, instant search + subfolder toggle, `List / Tile Grid` switcher, and primary **Upload** / **New Folder** actions.

### 2. In-App File & Folder Organization (`feat/v0.4.0-file-rename-move-copy`)
- [x] **Rename, Move & Duplicate Endpoints (`POST /api/rename`, `POST /api/move`, `POST /api/copy`)**:
  - Require `AccessMode::ReadWrite` (`403 Forbidden` in `read_only` and `drop_box` modes) and validate both source and destination paths with `resolve_safe_path` + `symlink_metadata` to prevent traversal or symlink escapes.
  - Broadcast `fs_change` over SSE (`GET /api/events`) after rename, move, or duplicate so all connected tabs refresh automatically.
- [x] **Web UI Context Menu & Batch Move Modal (`assets/index.html`)**:
  - Add inline Rename action, right-click / long-press context menu on rows and tiles, and a **"Move Selected..."** folder-tree picker in the multi-select action bar (hidden when `access_mode !== 'read_write'`).

### 3. Expiring & Single-Download Direct Share Links (`feat/v0.4.0-expiring-share-links`)
- [x] **Scoped Share Token Generator (`POST /api/share`, `GET /s/<token>`, `DELETE /api/share/<token>`, `PR #41`)**:
  - Generate capability URLs (`/s/<token>`) for a specific file or subfolder with configurable expiration (`15m`, `1h`, `24h`, or `Until Server Stops`), optional download count limit (`1 download` / `Unlimited`), and optional bypass of the global board password for that single scoped item.
  - Enforce `AccessMode` (`403` in `drop_box` mode) and render a dedicated QR code + copy link popover for each generated `/s/<token>` URL.
  - Display active share links in a lightweight **Active Links** list (with one-click Revoke) in the web Share modal and/or desktop Inspector.

### 4. Modern Video & Audio Preview Experience (`feat/v0.4.0-modern-media-preview`)
- [x] **Modern Embedded Video Player (`#preview-dialog`)**:
  - Replace raw browser `<video controls>` with a modern embedded HTML5 video player (bundled at compile time, zero external CDN dependencies) styled for **Cukup Kopi** / **Cukup Terang**.
  - Support custom scrub/seek bar with buffer progress, playback speed (`0.5x`, `1x`, `1.25x`, `1.5x`, `2x`), volume/mute, Picture-in-Picture, fullscreen toggle, and keyboard shortcuts (`Space`, `J`/`L`, `M`, `F`) with HTTP `206 Partial Content` seeking.
- [x] **Modern Custom Audio Player & Live Visualizer (`PR #44`)**:
  - Replace the default browser `<audio>` bar with a modern custom audio player powered by the Web Audio API (`AnalyserNode` live frequency bars / waveform scrub bar).
  - Display track title, format/duration badge, playback speed (`0.75x` to `2x`), loop toggle, volume control, and previous/next track navigation across audio files in the active folder.

### 5. Modern Image, PDF, Rich Document & Unsupported File Modal (`feat/v0.4.0-modern-doc-and-fallback-preview`)
- [x] **Modern Image Lightbox & PDF Viewer (`#preview-dialog`)**:
  - **Image Viewer**: Smooth pan & pinch/scroll-wheel zoom (`Fit`, `100%`, `200%`), `90deg` rotate button, resolution (`W x H`) + file size badge, and gallery counter (`3 / 12`) with arrow-key navigation.
  - **PDF Viewer**: Modern embedded PDF previewer with page indicator, zoom controls, clean loading skeleton, and one-click Download / Open actions.
- [x] **Formatted Markdown, Line-Numbered Code & CSV Table Inspector**:
  - Render `.md` files with clean typography, tables, task lists, and code blocks (with a **Rendered / Raw** toggle and strict HTML sanitization).
  - Add line numbers, word-wrap toggle, and one-click **Copy Code** to source code previews, plus scrollable table rendering for `.csv` / `.tsv` files.
- [x] **Modern Unsupported / Binary File Preview Modal (`PR #43`)**:
  - Replace plain "cannot preview" text with a dedicated, well-designed fallback card inside `#preview-dialog`: category-specific **Tabler Icon** inside a tinted squircle badge, human-readable file type description (for `.zip`, `.dmg`, `.exe`, `.iso`, `.bin`, etc.), exact file size, modified timestamp, and primary **Download** CTA.

### 6. Full Web App Security Audit & Hardening (`feat/v0.4.0-web-security-audit`)
- [x] **DOM XSS & Content-Security-Policy Hardening (`assets/index.html`, `src/server.rs`, `PR #42`)**:
  - Audit every DOM rendering path in `assets/index.html` to eliminate unsafe `innerHTML` interpolation of filenames, paths, or scratchpad text (enforce `textContent` / safe DOM builders and strict Markdown sanitization).
  - Enforce strict `Content-Security-Policy`, `X-Content-Type-Options: nosniff`, `X-Frame-Options: SAMEORIGIN`, and `Referrer-Policy: no-referrer` headers on `/` and all API responses.
- [x] **Request Integrity, Auth Rate-Limiting & Access Matrix Audit (`PR #42`)**:
  - Validate `Origin` / `Referer` (or custom CSRF token) on state-mutating `POST` / `DELETE` endpoints, tighten `/api/login` brute-force rate limiting, and add automated security integration tests covering `read_only`, `drop_box`, `is_ip_blocked`, path traversal, and symlink escape scenarios.

### 7. Modern Web Animations & Micro-Interactions (`feat/v0.4.0-modern-web-animations`)
- [x] **Upgraded Motion Choreography (`assets/index.html`, `PR #46`)**:
  - Smooth spring-physics modal open/close transitions, `#preview-dialog` lightbox scale/crossfade via View Transitions API, skeleton shimmer loading states while fetching directories/thumbnails, smooth List-to-Tile Grid transitions, and tactile micro-interactions on buttons, checkboxes, and the floating Transfer Tray (respecting `prefers-reduced-motion`).

### 8. Full Keyboard Navigation, Command Palette & Subfolder Search (`feat/v0.4.0-keyboard-shortcuts-and-search`)
- [x] **Desktop-Class Keyboard Shortcuts in Web App (`assets/index.html`, `PR #45`)**:
  - `Cmd/Ctrl + K` or `/`: Focus instant search / open quick command palette.
  - `Cmd/Ctrl + A`: Select all visible items in current directory.
  - `Arrow Up / Down / Left / Right`: Navigate focus across table rows or grid tiles.
  - `Space`: Quick-preview currently focused file in `#preview-dialog`.
  - `Enter`: Open focused folder or download focused file.
  - `Delete / Backspace`: Trigger delete confirmation for selected items (when `allow_delete` and `read_write` are enabled).
- [x] **Recursive Subdirectory Search (`GET /api/search?q=<query>&path=<rel>`, `PR #45`)**:
  - Allow searching across all nested subdirectories (capped at safe traversal depth and entry count, `403` in `drop_box` mode) when the user toggles **"Search subfolders"** in the search bar.

### 9. Tactile UI Sound Effects for Desktop & Web (`feat/v0.4.0-tactile-ui-sounds`)
- [x] **Synthesized Desktop UI Audio Feedback (`src/audio.rs`, `src/main.rs`, `PR #40`)**:
  - Add subtle, low-latency synthesized PCM sound effects (zero external audio asset files) for **Button Click / Toggle**, **Server Started** (ascending chime), **Server Stopped** (descending chime), **Copy Link**, and **Error / Warning**.
  - Add an **UI Sound Effects** toggle (`sound_enabled`) in the Settings window (staged in `PendingConfigDraft` and persisted in `config.json` / `xshared.json`).
- [x] **Web App Web Audio API Feedback (`assets/index.html`, `PR #40`)**:
  - Implement a lightweight Web Audio API (`AudioContext`) synthesizer for subtle **click**, **upload/download complete**, **new folder**, and **error** tones, paired with a **Sound Effects** toggle in `#settings-dialog` (persisted in `localStorage`).

### 10. Monochrome OS, Browser, Device & Network Icons (`feat/v0.4.0-mono-device-and-os-icons`)
- [x] **Structured Client OS & Browser Metadata (`src/server.rs`, `PR #39`)**:
  - Extend `ConnectedClientDto` with structured `os_kind` (`macos`, `ios`, `ipados`, `windows`, `android`, `linux`, `unknown`) and `browser_kind` (`safari`, `chrome`, `firefox`, `edge`, `opera`, `cli`, `browser`) parsed from `User-Agent`.
  - Expose structured `kind` on `NetworkInterfaceInfo` (`wifi`, `ethernet`, `vpn`, `hotspot`, `lan`) so UI layers can map every adapter cleanly to an icon.
- [x] **Embedded Monochrome Tabler Icon Set (`assets/tabler/*.svg`, `src/main.rs`, `assets/index.html`, `PR #39`)**:
  - Embed official monochrome **Tabler Icons** (`2px` stroke, `currentColor` / single-tone `p.ink_soft` or `p.accent`) for OS & devices (`brand-apple`, `brand-windows`, `brand-android`, `brand-ubuntu`, `device-mobile`, `device-laptop`), browsers (`brand-safari`, `brand-chrome`, `brand-firefox`, `brand-edge`, `terminal`), and network adapters (`wifi`, `plug-connected`, `shield-lock`, `access-point`).
  - Render crisp paired OS + Browser mono icons in the desktop **Connected Devices & Sessions** modal, network adapter pills in **Settings**, tunnel provider badges, and web **Sidebar / Unsupported File Modal** (zero emojis or multi-color third-party icons).

---

## Milestone 4: `v0.5.0` (Multi-Folder Virtual Mounts, Background Tray Mode, WebDAV & Native Installers)

Target integration branch: `v0.5.0` (branched from `main` after `v0.4.0` release).

### 1. Multiple Shared Folders / Virtual Mounts (`feat/v0.5.0-virtual-folder-mounts`)
- [x] **Multi-Root Virtual Filesystem (`src/server.rs`, `src/main.rs`, `PR #49`)**:
  - Allow adding multiple local directories from different drives or paths (for example, `~/Downloads`, `~/Pictures`, `/Volumes/ExternalSSD/Media`) and presenting them as top-level virtual folders on the web board while preserving canonical path isolation per mount.
  - Every endpoint resolves through `resolve_virtual_path` (mount name stripped, then `resolve_safe_path` + `symlink_metadata` per mount), single-mount installs keep unprefixed paths, Settings gained an add/remove folder list, and `--mount <PATH>` is repeatable.

### 2. System Tray / macOS Menu Bar Mode (`feat/v0.5.0-system-tray-menubar`)
- [x] **Background Tray Icon & Quick Menu (`src/tray.rs`, `src/main.rs`, `PR #50`)**:
  - Allow closing or minimizing the main window into the macOS Menu Bar or Windows/Linux System Tray so the HTTPS server continues running silently in the background, with quick tray actions (`Copy LAN URL`, `Copy Public Tunnel URL`, `Start / Stop Server`, `Open Window`, `Quit`).
  - `tray-icon` is target-gated to macOS/Windows/Linux (Linux uses the D-Bus `ksni` backend, no GTK needed); tray events are polled from the eframe update loop, labels follow the app language, and the old quit confirmation still appears when no tray host is available.

### 3. Native WebDAV Mount Support (`feat/v0.5.0-webdav-mount`)
- [x] **OS File Manager Integration (`/dav/*`, `PR #51`)**:
  - Expose an optional WebDAV endpoint (`PROPFIND`, `GET`, `PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`) on `/dav` so macOS Finder (`Cmd + K` -> `https://<LAN_IP>:8787/dav`), Windows Explorer (`Map Network Drive`), Linux Nautilus/Dolphin, and iOS Files app can mount `xshared` as a native network drive without opening a web browser.
  - Basic auth uses the host password (any username), Read-Only blocks writes, `allow_delete` gates DELETE/MOVE, Drop-Box disables WebDAV, symlinks are never served, and LOCK advertises `DAV: 1, 2` so Finder and Explorer will write.

### 4. DLNA / UPnP Media Server for VLC, Infuse & Smart TVs (`feat/v0.5.0-dlna-media-server`)
- [x] **SSDP Discovery Responder (`src/dlna.rs`, `PR #52`)**:
  - Multicast UDP listener (`239.255.255.250:1900`) bound to the active physical LAN IPv4 interface (`resolve_advertised_ip`, avoiding VPN interfaces).
  - Respond to `M-SEARCH` (`ssdp:all`, `upnp:rootdevice`, `urn:schemas-upnp-org:device:MediaServer:1`, `ContentDirectory:1`, `ConnectionManager:1`) and emit periodic `NOTIFY` (`ssdp:alive`) + `ssdp:byebye` on stop.
- [x] **UPnP Device/Service XML & SOAP `ContentDirectory:1` (`axum` plain-HTTP DLNA listener, default port `8200`, `PR #52`)**:
  - Serve `GET /dlna/device.xml`, `GET /dlna/ContentDirectory.xml`, and `GET /dlna/ConnectionManager.xml` over plain HTTP (required by VLC, Kodi, and Smart TV UPnP stacks).
  - Implement `POST /dlna/control/ContentDirectory` (`Browse` with `BrowseDirectChildren` & `BrowseMetadata`, pagination `StartingIndex`/`RequestedCount`, and DIDL-Lite XML `<container>` / `<item>` mapping validated via `resolve_safe_path` + `symlink_metadata`) and `POST /dlna/control/ConnectionManager` (`GetProtocolInfo`).
- [x] **DLNA HTTP Media & Subtitle Streaming (`GET /dlna/media/*`, `PR #52`)**:
  - Stream video, audio, and image files with full HTTP `206 Partial Content` byte-range seeking, `transferMode.dlna.org: Streaming`, `contentFeatures.dlna.org`, and external `.srt` / `.vtt` subtitle `<res>` / `CaptionInfo.sec` discovery.
  - Reuse `xshared` `speed_limit_kbps` throttling, live telemetry counters, `is_ip_blocked` enforcement, and automatically disable DLNA when `AccessMode::DropBox` is active.
- [x] **Desktop Settings Toggle & CLI Flags (`src/main.rs`, `src/server.rs`, `PR #52`)**:
  - Add **Enable DLNA Media Server** toggle + DLNA HTTP port field in Settings (staged in `PendingConfigDraft`), plus `--dlna` and `--dlna-port <PORT>` CLI flags.

### 5. Interactive TUI & Zero-GUI Server Binary (`feat/v0.5.0-tui-and-headless-server`)
- [x] **Interactive Terminal Dashboard (`--tui`, `src/tui.rs` via `ratatui` + `crossterm`, `PR #53`)**:
  - Full terminal UI styled in **Cukup Kopi** colors for SSH sessions and CLI-only servers (Ubuntu Server, Debian, Raspberry Pi, Docker).
  - Live panels: active LAN / `.local` / Public URL switcher with **Unicode QR Code** rendered directly in the terminal, real-time upload/download throughput sparkline, **Connected Devices & Sessions** inspector (with `Revoke` / `Block` keybindings), scrollable **Activity Logs**, and hotkeys (`[s]` Start/Stop, `[m]` Cycle Access Mode, `[t]` Toggle Tunnel, `[c]` Scratchpad, `[q]` Quit).
- [x] **Zero-GUI Server Feature Flag & Release Binaries (`Cargo.toml`, `.github/workflows/release-portable.yml`, `PR #53`)**:
  - Gate `eframe` / `egui` / `rfd` / `window-vibrancy` behind a `gui` Cargo feature (`default = ["gui", "tui"]`) so `--no-default-features --features tui` compiles a compact, zero-GTK/X11/Wayland binary (`xshared-cli-linux-x86_64`, `xshared-cli-linux-arm64`) for headless Linux servers.

### 6. Desktop Frontend Module Refactor (`feat/v0.5.0-desktop-module-refactor`)
- [x] **Split `src/main.rs` (4.6k lines) into focused modules (`PR #54`)**:
  - `src/app/mod.rs`: `XSharedDesktopApp` struct and the lifecycle methods (`new`, `tr`, `create_config_draft`, `apply_config_draft`, `persist_config`, server and tunnel start/stop).
  - `src/app/view.rs`: the `eframe::App::update` body, decomposed per region (titlebar, hero card, config modal, about, quit, clipboard, clients, logs window, traffic popover) instead of one 2.7k-line function.
  - `src/theme.rs`: `CukupBoardPalette`, `ColorMode`, `apply_board_visuals`, `sync_macos_window_appearance`, `apply_native_*` vibrancy helpers.
  - `src/widgets.rs`: `tile_button*`, `board_text_input*`, `board_checkbox`, `paint_capsule_button_chrome`, `tile_frame`, `dialog_frame`.
  - `src/format.rs`: `format_*` helpers, `SpeedUnit`, `os_icon_name`, `browser_icon_name`, `interface_icon_name`.
  - `src/config.rs`: `PersistedAppConfig`, `PendingConfigDraft`, CLI parsing (`parse_cli_config`, `CliOverrides`, `find_available_port`).
  - `src/motion.rs`: spring solver (`animate_spring_f32`, `reset_spring_f32`, `SecondOrderSpringState`) and `throughput` chart painting.
  - Keep `src/main.rs` as a thin bootstrap only (`main`, `mod` declarations, `eframe::run_native`). Requires zero behavior change: the portable binary must stay identical, `cargo check` and `cargo build --release` clean, and all desktop windows verified manually under both Cukup themes.

### 7. Native OS Application Bundles & Signed Packages (`feat/v0.5.0-native-os-installers`)
- [x] **First-Class OS Packages in GitHub Releases (`.github/workflows/release-portable.yml`, `PR #55`)**:
  - **macOS**: Build `xshared.app` bundle and `.dmg` disk image (double-clickable from Finder without terminal commands) alongside the portable binary.
  - **Windows**: Build `.msi` / WiX installer with Start Menu shortcut and Windows Explorer *"Share with xshared"* context-menu integration alongside the portable `.exe`.
  - **Linux**: Build `.AppImage`, `.deb`, and `.rpm` packages with `.desktop` launcher entry and application icon integration.

---

## Milestone 5: `v0.6.0` (Resumable Chunked Transfers, Clipboard History, Safe Trash & Live FS Watchdog)

Target integration branch: `v0.6.0` (branched from `main` after `v0.5.0` release).

### 1. Resumable Chunked Uploads & Recovery (`feat/v0.6.0-resumable-chunked-uploads`)
- [x] **Chunked Upload Protocol (`POST /api/upload/init`, `PUT /api/upload/chunk`, `POST /api/upload/complete`, `PR #57`)**:
  - Support chunked multi-GB file uploads with optional per-chunk SHA-256 checksum verification, allowing paused or interrupted transfers on unstable Wi-Fi or mobile Safari to resume from the last committed byte offset.
  - Integrate pause/resume buttons directly into the web **Transfer Tray** (`#transfer-tray`) and clean up abandoned partial `.part` files automatically on expiry or server stop.

### 2. LAN Chat & Rich Clipboard History (`feat/v0.6.0-clipboard-history-and-lan-chat`)
- [x] **Chronological LAN Clipboard & Quick-Message Feed (`GET/POST /api/clipboard/history`, `PR #58`)**:
  - Upgrade the single-slot Scratchpad into a chronological LAN text/link feed showing sender device label (`iPhone · Safari`, `Host`), timestamp, one-click Copy, pin item, and clear history controls, synchronized in real time via SSE.

### 3. Safe Trash / Undo Delete & Conflict-Safe Uploads (`feat/v0.6.0-trash-bin-and-conflict-policy`)
- [x] **Soft-Delete Trash Staging (`.xshared-trash`) & Upload Conflict Policy (`PR #59`)**:
  - Optional host toggle to move deleted items into `.xshared-trash/` instead of permanent unlink, with one-click **Restore** and **Empty Trash** in both desktop and web UI.
  - Configurable upload filename conflict handling (`Auto-Rename (1)`, `Overwrite`, `Skip`) in Settings and web Upload modal.

### 4. Host Folder Watchdog & Bounded Thumbnail Cache (`feat/v0.6.0-fs-watcher-and-thumb-cache`)
- [x] **Native Filesystem Watcher (`notify`) & LRU Thumbnail Cache (`src/server.rs`, `PR #60`)**:
  - Watch the shared directory for external host-side changes (files added, renamed, or deleted via Finder/Explorer) and broadcast `fs_change` over SSE (`GET /api/events`) so connected browsers stay in sync automatically.
  - Add a bounded disk/memory LRU thumbnail cache for `GET /api/thumb` to make large photo/video directories scroll smoothly.

---

## Milestone 6: `v0.7.0` (Multi-User RBAC, Scheduled Sharing, Audit Export & Background Daemon Service)

Target integration branch: `v0.7.0` (branched from `main` after `v0.6.0` release).

### 1. Multi-User Accounts & Per-Folder Role-Based Access (`feat/v0.7.0-multi-user-rbac`)
- [ ] **Named Guest / Team Accounts & Scoped Permissions (`src/server.rs`, `src/main.rs`)**:
  - Support optional named user accounts or guest PINs with roles (`Admin`, `Editor`, `Viewer`, `Drop-Box Guest`) and optional per-user subfolder scope restrictions.
  - Surface authenticated username alongside device label in the **Connected Devices & Sessions** inspector with individual per-user revocation.

### 2. Time-Scheduled & Quota-Limited Sharing (`feat/v0.7.0-scheduled-sharing`)
- [ ] **Auto-Stop Timers & Download Quotas (`src/main.rs`, `src/server.rs`)**:
  - Allow setting an automatic server stop timer (`15m`, `1h`, `4h`, or custom schedule) or maximum total download count, displaying a live countdown pill in the desktop Hero Card and notifying connected web clients before shutdown.

### 3. Structured Audit Log Export & Native Notifications (`feat/v0.7.0-audit-export-and-notifications`)
- [ ] **Audit Log Export (JSON/CSV) & Desktop Alerts**:
  - Add **Export Logs (`.json` / `.csv`)** to the frameless **Activity Logs** window (`xshared_logs_viewport`) for compliance/record keeping.
  - Optional native OS desktop notifications (on file upload completion, new device join, or failed login attempts) and optional webhook callback (`POST` JSON event).

### 4. Background Service / Headless Daemon Mode (`feat/v0.7.0-daemon-service-mode`)
- [ ] **OS Service Installer CLI (`xshared service install / uninstall / status`)**:
  - Built-in CLI subcommands to register, start, stop, and inspect `xshared --headless` as a background user service (`launchd` on macOS, Windows Task/Service, and `systemd --user` on Linux) for always-on NAS/home-lab file & DLNA sharing.
