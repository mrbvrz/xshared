# Roadmap & TODO List (`xshared`)

This document tracks planned features, architectural improvements, and packaging milestones for upcoming releases of **xshared**.

---

## Milestone 1: `v0.2.0` (Streaming Media, Folder Upload & Clipboard Sync)

### 1. Streaming & Resumable Transfers
- [ ] **HTTP Byte-Range Support (`206 Partial Content`)**:
  - Parse `Range: bytes=<start>-<end>` headers in `/api/view` and `/api/download` (`src/server.rs`).
  - Enable instant timeline seeking on large in-app video (`.mp4`, `.mkv`, `.webm`) and audio files without waiting for the entire file to buffer.
  - Allow interrupted browser downloads to resume from the last received byte offset.
- [ ] **Zero-Buffer Streaming ZIP Generation**:
  - Stream ZIP entries directly to the HTTP response body using an async pipe instead of buffering inside `Cursor<Vec<u8>>`, removing the `512 MB` in-memory ZIP limit (`MAX_ZIP_SOURCE_BYTES`).
- [ ] **Recursive Folder Drag-and-Drop Upload**:
  - Support directory tree uploads from the browser (`webkitGetAsEntry` / `webkitRelativePath`) so visitors can drag and drop an entire folder into the web app while preserving nested subdirectories.
- [ ] **Per-File Upload Queue & Pause/Cancel**:
  - Expand the web app's Google-Drive-style **Transfer Tray** to track outbound uploads alongside downloads, with per-file progress bars and individual cancel controls.

### 2. Live Telemetry, Connected Peers & Bandwidth Charts
- [ ] **Real-Time Connected Peers / Active Visitors Counter**:
  - Track active browser sessions and open web tabs via lightweight heartbeat / Server-Sent Events (`GET /api/events`).
  - Display a live connected-visitors indicator (for example, `3 connected`) in the desktop app status bar and web app header.
- [ ] **Live Upload & Download Throughput Sparkline Chart**:
  - Render a real-time rolling 60-second bandwidth chart (upload vs. download throughput curves in `KB/s` and `MB/s`) in the desktop telemetry panel and web app status monitor.

### 3. Instant LAN Clipboard & Text Scratchpad
- [ ] **Bidirectional Text / Snippet Board**:
  - Add a lightweight **Scratchpad** modal in both the desktop app and web app (`GET /api/clipboard`, `POST /api/clipboard`).
  - Allow instant sharing of links, code snippets, Wi-Fi passwords, or notes between the desktop host and mobile devices without creating a `.txt` file.

---

## Milestone 2: `v0.3.0` (Persistence, Access Control & ZeroConf Discovery)

### 1. Configuration Persistence
- [ ] **Save Settings Across Restarts**:
  - Persist user preferences (Shared Folder path, HTTPS Port, Appearance Mode, Language, Speed Limit, and Permissions) to the OS config directory (`dirs::config_dir()/xshared/config.json`) or a portable `xshared.json` next to the binary when `--portable-config` is passed.

### 2. Granular Permissions & Client Management
- [ ] **Permission Presets in Configuration Modal**:
  - **Read-Only Mode**: Allow visitors to browse, preview, and download files while disabling `/api/upload` and `/api/mkdir`.
  - **Drop-Box Mode (Upload Only)**: Allow visitors to upload files without listing existing directory contents.
  - **Full Read/Write Mode**: Allow listing, previewing, uploading, creating folders, renaming, and optional deletion.
- [ ] **Connected Devices & Session Inspector**:
  - Display active connected client IPs and User-Agents in the desktop app, with a one-click **Revoke / Disconnect** button per session.
- [ ] **One-Time / Expiring Share Links**:
  - Generate time-limited or single-download token URLs (`/s/<token>`) for sharing a specific file or subfolder.

### 3. Local Network Discovery, Public Tunneling & Trusted TLS
- [ ] **One-Click Public Tunneling Integration (Cloudflare Tunnel, ngrok, Pinggy / Bore)**:
  - Add an optional **Public Tunnel** toggle in the desktop app that spawns or connects to `cloudflared` (Cloudflare Quick Tunnels), `ngrok`, or a custom tunnel provider.
  - Automatically switch the main hero URL and QR code between LAN-only (`https://192.168.x.x:8787`) and the temporary public tunnel URL (`https://*.trycloudflare.com` / `https://*.ngrok-free.app`) for sharing files beyond the local Wi-Fi network.
- [ ] **mDNS / Bonjour Broadcast (`xshared.local`)**:
  - Broadcast `_https._tcp.local.` (`xshared.local`) on the local network so browser visitors can open `https://xshared.local:8787` even when DHCP assigns a new LAN IP.
- [ ] **Downloadable Local Root CA Certificate**:
  - Persist a local Root CA certificate and expose a one-click **Download Root CA (`.crt` / `.mobileconfig`)** option so iOS, Android, macOS, and Windows devices can trust `xshared` HTTPS connections permanently with zero browser warning.
- [ ] **Network Interface Selector**:
  - Allow choosing a specific network adapter (Wi-Fi, Ethernet, Tailscale/WireGuard VPN, or Hotspot) when multiple LAN interfaces are active.

---

## Milestone 3: `v0.4.0` (Rich Media Grid, File Operations & Native Packaging)

### 1. Web App File Management, App-Shell Layout & View Modes
- [ ] **Fixed App-Shell Layout with Dedicated Internal Scrollable Viewport**:
  - Structure the web app as a locked full-viewport shell (`height: 100dvh; overflow: hidden`) so the top header bar, breadcrumb/search toolbar, and bottom telemetry status bar stay permanently anchored while only the inner file and folder container scrolls independently.
- [ ] **Switchable List View & Tile Grid View Toggle**:
  - Add a view-mode switcher (`List View` vs. `Tile View`) in the web app toolbar with `localStorage` persistence, responsive tile cards for folders and files, and on-demand server thumbnail previews (`GET /api/thumb?path=<rel>`) for images and videos.
- [ ] **In-App File Rename & Move**:
  - Add `POST /api/rename` and `POST /api/move` endpoints (gated by host permission) so users can organize files and folders directly from the web browser.
- [ ] **In-App Markdown & Syntax-Highlighted Code Preview**:
  - Render `.md` files with formatted Markdown preview and add line numbers to source code previews inside `#preview-dialog`.
- [ ] **Keyboard Shortcuts in Web App**:
  - Support `Ctrl/Cmd + A` (Select All), `Delete / Backspace` (Delete selected when permitted), `Space` (Quick Preview focused row), and `/` (Focus search filter).
- [ ] **Spring-Physics UI Choreography & Fluid Micro-Interactions**:
  - Introduce Framer-Motion-caliber spring physics and layout choreography across both the web app and desktop GUI:
    - Web App: spring-based easing curves (`linear(...)` / custom spring solver), seamless layout FLIP & View Transitions for directory navigation, staggered row entrance, and fluid modal/tray expansion.
    - Desktop App (`egui`): second-order spring damper interpolation for modal transitions, card state morphing, and interactive button feedback.

### 2. Desktop UX & Packaging
- [ ] **System Tray / macOS Menu Bar Mode**:
  - Allow minimizing `xshared` to the macOS Menu Bar or Windows/Linux System Tray so the HTTPS server continues running silently in the background.
- [ ] **Multiple Shared Folders (Virtual Mounts)**:
  - Support sharing multiple local folders simultaneously as top-level virtual directories.
- [ ] **Native OS Bundles in GitHub Releases**:
  - Package `xshared.app` / `.dmg` for macOS (double-clickable from Finder without `chmod +x`), `.msi` installer for Windows, and `.AppImage` / `.deb` packages for Linux alongside the raw portable binaries.
