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

## Milestone 2: `v0.3.0` (Public Tunneling, Granular Access Control, Trusted TLS & ZeroConf Network)

Target integration branch: `v0.3.0` (branched from `main`). Every feature below is developed on its own topic branch (`feat/v0.3.0-<slug>`) and merged via Pull Request into `v0.3.0`.

### 1. One-Click Public Tunneling Integration (`feat/v0.3.0-public-tunneling`)
- [x] **Multi-Provider Tunnel Supervisor (`src/tunnel.rs`, `src/main.rs`)**:
  - Add an asynchronous child-process supervisor supporting:
    - **Cloudflare Quick Tunnels (`cloudflared`)**: Zero-account instant tunnel via `cloudflared tunnel --url https://127.0.0.1:<port> --no-tls-verify`, parsing the live `https://<random>.trycloudflare.com` URL from stderr.
    - **ngrok (`ngrok`)**: Spawning `ngrok http https://127.0.0.1:<port>` (with optional auth token in Settings) and reading the public forwarding URL.
    - **Pinggy / Bore / Custom SSH Tunnel**: Built-in support for `bore` or passwordless SSH reverse tunnel (`ssh -R 80:127.0.0.1:<port> a.pinggy.io`) when `cloudflared` or `ngrok` is not installed.
  - Automatic binary detection (`which cloudflared` / `ngrok` / `ssh`) with clear bilingual installation hint if a selected binary is missing.
  - Clean process lifecycle: automatically terminate the tunnel subprocess when `Stop Server` is clicked or when `xshared` exits.
- [x] **LAN vs. Public URL & QR Switcher in Hero Card**:
  - Add a compact **Public Tunnel** toggle pill in the desktop hero card / settings.
  - When a public tunnel is active, allow one-click switching of the main hero URL, copy button, and scannable QR code between **LAN Mode (`https://192.168.x.x:8787`)** and **Public Mode (`https://*.trycloudflare.com`)** so external users outside the local Wi-Fi can access the board immediately.
  - Expose active tunnel URL in `GET /api/list` / `GET /api/stats` so the Web App QR Code Modal (`#qr-dialog`) can also toggle between the Local Wi-Fi QR and Public Tunnel QR.

### 2. Granular Permission Modes & Access Presets (`feat/v0.3.0-permission-presets`)
- [ ] **Three Host Access Modes (`AccessMode` enum in `src/server.rs` & `src/main.rs`)**:
  - **Full Read/Write Mode (`read_write`, default)**: Visitors can list, preview, download, zip, upload files/folders, create folders, use the LAN scratchpad, and optionally delete (when `allow_delete` is checked).
  - **Read-Only Mode (`read_only`)**: Visitors can browse directories, preview media/documents, and download files or ZIP archives, while `POST /api/upload`, `POST /api/mkdir`, `DELETE /api/delete`, and `POST /api/clipboard` are blocked at the HTTP layer (`403 Forbidden`) and upload/mkdir controls are hidden in the web UI.
  - **Drop-Box / Upload-Only Mode (`drop_box`)**: Visitors can upload files and folders into the shared directory (ideal for collecting assignments or event photos), while directory listing (`GET /api/list`), file previews (`GET /api/view`), and downloads (`GET /api/download`, `GET /api/zip`) return an empty drop-box state or `403 Forbidden`.
- [ ] **Segmented Permission Selector in Desktop Settings & Persisted Config**:
  - Add a 3-way segmented selector (`Read/Write`, `Read-Only`, `Drop-Box`) in the desktop Configuration modal and persist `access_mode` inside `config.json` / `xshared.json` and `--access-mode <read-write|read-only|drop-box>` CLI flag.

### 3. Connected Devices & Client Session Inspector (`feat/v0.3.0-session-inspector`)
- [ ] **Client Registry & Metadata Tracking (`src/server.rs`)**:
  - Track active client sessions and SSE visitors by IP address, parsed device/browser label from `User-Agent` (for example, `iPhone · Safari`, `macOS · Chrome`, `Android · Chrome`, `Windows · Edge`), connection timestamp, and total bytes uploaded/downloaded per client.
  - Support an explicit per-client block/kick list or session revocation (`POST /api/sessions/revoke` / desktop action) that invalidates the client's session cookie and closes their SSE stream.
- [ ] **Desktop Connected Peers Modal / Drawer (`src/main.rs`)**:
  - Make the connected-visitors indicator (`users` icon + count) in the bottom status bar clickable to open a **Connected Devices** modal listing each active device, IP address, transfer volume, and a one-click **Disconnect / Revoke** button.

### 4. Network Interface Selector, mDNS (`xshared.local`) & Trusted Root CA (`feat/v0.3.0-network-mdns-and-ca`)
- [ ] **Network Interface / Adapter Selector (`src/server.rs`, `src/main.rs`)**:
  - Enumerate all active local IPv4 network interfaces (Wi-Fi, Ethernet, Tailscale / ZeroTier / WireGuard VPN, Personal Hotspot) and allow switching which adapter IP is advertised in the hero URL, TLS SAN certificate, and QR code.
- [ ] **ZeroConf mDNS / Bonjour Responder (`xshared.local`)**:
  - Broadcast `xshared.local` (`_https._tcp.local.`) on the local network and include `xshared.local` in the generated TLS certificate's Subject Alternative Names (SANs) so devices can connect via `https://xshared.local:8787` even if DHCP changes the host IP.
- [ ] **Persistent Local Root CA & One-Click Trust Profile (`GET /api/ca.crt`, `GET /api/ca.mobileconfig`)**:
  - Generate and persist a dedicated local Root CA keypair in the `xshared` config directory (`root-ca.pem`, `root-ca-key.pem`) and sign the server's leaf TLS certificate with it.
  - Expose a **Download Root CA (`.crt` / iOS `.mobileconfig`)** button in the web app Settings modal and desktop Settings so users on iOS, Android, macOS, and Windows can trust `xshared` once and never see a self-signed browser warning again.

---

## Milestone 3: `v0.4.0` (In-App File Operations, Rich Preview, Expiring Share Links & Keyboard UX)

Target integration branch: `v0.4.0` (branched from `main` after `v0.3.0` release).

### 1. In-App File & Folder Organization (`feat/v0.4.0-file-rename-move-copy`)
- [ ] **Rename, Move & Duplicate Endpoints (`POST /api/rename`, `POST /api/move`, `POST /api/copy`)**:
  - Host-permission-gated endpoints with strict `resolve_safe_path` and `symlink_metadata` validation to rename files/folders, move selected items into another subfolder, or duplicate items directly from the browser.
- [ ] **Web UI Context Menu & Batch Move Modal (`assets/index.html`)**:
  - Add inline Rename action, right-click / long-press context menu on rows and tiles, and a **"Move Selected..."** folder-tree picker in the multi-select action bar.

### 2. Expiring & Single-Download Direct Share Links (`feat/v0.4.0-expiring-share-links`)
- [ ] **Scoped Share Token Generator (`/s/<token>`)**:
  - Generate capability URLs for a specific file or subfolder with configurable expiration (`15m`, `1h`, `24h`, or `Until Server Stops`), optional download count limit (`1 download` / `Unlimited`), and optional bypass of the global board password for that single scoped item.
  - Include a dedicated QR code for each generated `/s/<token>` link so the host or an authenticated user can share a single file via QR without exposing the rest of the shared directory.

### 3. Rich Markdown, Syntax-Highlighted Code & Media Gallery (`feat/v0.4.0-rich-markdown-and-code-preview`)
- [ ] **Formatted Markdown & Line-Numbered Code Viewer in `#preview-dialog`**:
  - Render `.md` files with clean typography, tables, and task lists (with a Raw / Rendered toggle), and add line numbers, word-wrap toggle, and one-click Copy Code to source code previews.
- [ ] **CSV / JSON Table Inspector & EXIF / Media Metadata**:
  - Render `.csv` and `.tsv` previews as a scrollable structured table and display image resolution / media duration badges inside the preview header.

### 4. Full Keyboard Navigation & Command Palette (`feat/v0.4.0-keyboard-shortcuts-and-search`)
- [ ] **Desktop-Class Keyboard Shortcuts in Web App (`assets/index.html`)**:
  - `Cmd/Ctrl + K` or `/`: Focus instant search / open quick command palette.
  - `Cmd/Ctrl + A`: Select all visible items in current directory.
  - `Arrow Up / Down / Left / Right`: Navigate focus across table rows or grid tiles.
  - `Space`: Quick-preview currently focused file in `#preview-dialog`.
  - `Enter`: Open focused folder or download focused file.
  - `Delete / Backspace`: Trigger delete confirmation for selected items (when permitted).
- [ ] **Recursive Subdirectory Search (`GET /api/search?q=<query>&path=<rel>`)**:
  - Allow searching across all nested subdirectories (capped at safe traversal depth and entry count) when the user toggles **"Search subfolders"** in the search bar.

---

## Milestone 4: `v0.5.0` (Multi-Folder Virtual Mounts, Background Tray Mode, WebDAV & Native Installers)

Target integration branch: `v0.5.0` (branched from `main` after `v0.4.0` release).

### 1. Multiple Shared Folders / Virtual Mounts (`feat/v0.5.0-virtual-folder-mounts`)
- [ ] **Multi-Root Virtual Filesystem (`src/server.rs`, `src/main.rs`)**:
  - Allow adding multiple local directories from different drives or paths (for example, `~/Downloads`, `~/Pictures`, `/Volumes/ExternalSSD/Media`) and presenting them as top-level virtual folders on the web board while preserving canonical path isolation per mount.

### 2. System Tray / macOS Menu Bar Mode (`feat/v0.5.0-system-tray-menubar`)
- [ ] **Background Tray Icon & Quick Menu**:
  - Allow closing or minimizing the main window into the macOS Menu Bar or Windows/Linux System Tray so the HTTPS server continues running silently in the background, with quick tray actions (`Copy LAN URL`, `Copy Public Tunnel URL`, `Start / Stop Server`, `Open Window`, `Quit`).

### 3. Native WebDAV Mount Support (`feat/v0.5.0-webdav-mount`)
- [ ] **OS File Manager Integration (`/dav/*`)**:
  - Expose an optional WebDAV endpoint (`PROPFIND`, `GET`, `PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`) on `/dav` so macOS Finder (`Cmd + K` -> `https://<LAN_IP>:8787/dav`), Windows Explorer (`Map Network Drive`), Linux Nautilus/Dolphin, and iOS Files app can mount `xshared` as a native network drive without opening a web browser.

### 4. Native OS Application Bundles & Signed Packages (`feat/v0.5.0-native-os-installers`)
- [ ] **First-Class OS Packages in GitHub Releases (`.github/workflows/release-portable.yml`)**:
  - **macOS**: Build `xshared.app` bundle and `.dmg` disk image (double-clickable from Finder without terminal commands) alongside the portable binary.
  - **Windows**: Build `.msi` / WiX installer with Start Menu shortcut and Windows Explorer *"Share with xshared"* context-menu integration alongside the portable `.exe`.
  - **Linux**: Build `.AppImage`, `.deb`, and `.rpm` packages with `.desktop` launcher entry and application icon integration.
