<p align="center">
  <img src="assets/icons/app-icon.svg" width="96" height="96" alt="xshared app icon">
</p>

<h1 align="center">xshared</h1>

<p align="center">
  <strong>Portable Cross-Platform HTTPS LAN File &amp; Folder Sharing Board</strong><br>
  Built with Rust (<code>eframe</code> / <code>egui</code> + <code>axum</code> + <code>rustls</code>) and styled with <strong>Cukup Themes</strong>.
</p>

<p align="center">
  <a href="#features">Features</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#cli--headless-mode">CLI &amp; Headless Mode</a> ·
  <a href="#building-from-source">Build from Source</a> ·
  <a href="#api-endpoints">API Reference</a> ·
  <a href="SECURITY.md">Security</a> ·
  <a href="TODO.md">Roadmap &amp; TODO</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

---

## Overview

**xshared** turns any local folder on your computer (defaulting to `Downloads`) into an encrypted **HTTPS** file board accessible from any browser on the same Wi-Fi or LAN. It ships as a **single self-contained portable binary** with zero external asset files required at runtime: the variable font (**Uncut Sans**), **Tabler Icons**, application icons, and the web application are embedded directly inside the executable.

---

## Screenshots

### Desktop Application
<p align="center">
  <img src="assets/screenshots/desktop-app.png" width="520" alt="xshared Desktop Application">
</p>

### Web Application
<p align="center">
  <img src="assets/screenshots/web-app.png" width="100%" alt="xshared Full-Width Web Application">
</p>

---

## Features

### Desktop Application (`eframe` / `egui`)
- **Single-File Portable Executable**: Runs directly on macOS, Windows, and Linux without an installer or external runtime assets.
- **Native OS Translucent Window Vibrancy**: Frameless, draggable windows on macOS (`NSVisualEffectView` `HudWindow`) and Windows (Acrylic / Mica) across the main control window, **Settings**, and **Activity Logs** windows, preserving **Cukup Kopi** (dark) and **Cukup Terang** (light) readability.
- **Default HTTPS, Persistent Local Root CA & ZeroConf mDNS (`xshared.local`)**: Generates and persists a local Root CA (`root-ca.pem` / `root-ca-key.pem`) to sign the server's leaf TLS certificate (with SANs for `localhost`, `127.0.0.1`, `xshared.local`, and all active local adapter IPs), broadcasts `xshared.local` via Bonjour/mDNS, and automatically redirects plain HTTP requests (`307`) to `https://`.
- **Network Interface Selector & One-Click Public Tunneling**: Choose `Auto IP` (automatically prioritizing physical Wi-Fi/Ethernet LAN over VPN) or any detected IPv4 adapter, or expose your board outside local Wi-Fi via **Cloudflare Quick Tunnels (`cloudflared`)**, **ngrok**, or **Pinggy SSH** with an animated **LAN IP / .local / Public** URL & QR switcher.
- **Granular Access Presets & Staged Configuration**: Switch between **Read / Write**, **Read-Only**, and **Drop-Box (Upload-Only)** presets inside a dedicated **Settings** window where changes are staged until **Save & Apply** is clicked and persisted (`config.json` / portable `xshared.json`).
- **Connected Devices & Session Inspector**: Click the bottom status bar visitors badge to inspect connected devices (`iPhone · Safari`, `macOS · Chrome`, etc.), IP addresses, per-client transfer volume, and one-click **Revoke / Block** controls.
- **Menu Bar / System Tray Mode**: Closing the window while the server is running hides it to the macOS menu bar or the Windows/Linux system tray, keeping the HTTPS server and active transfers alive. The tray menu can open the window, copy the LAN or public tunnel URL, start/stop the server, or quit.
- **Live 60-Second Throughput Sparkline, Bidirectional Scratchpad & Separate Logs Window**: Features a clickable 60-second bandwidth chart popover, shared **Scratchpad** (`GET/POST /api/clipboard`), live `HH:MM:SS` uptime counter with quit confirmation, real-time speed limiter (`KB/s` or `MB/s`), and a dedicated frameless **Activity Logs** window.

### Web Application (Full-Width `100dvh` App-Shell, Mobile-First)
- **Fixed `100dvh` App-Shell Layout**: Locks the top header bar, breadcrumb/search toolbar, contextual multi-select bar, and bottom telemetry status bar in place while only the inner file/folder viewport (`.table-card`) scrolls independently.
- **Switchable `List View` & `Tile Grid View` Toggle**: Switch between a multi-column sortable table and responsive `.tile-grid` cards (persisted in `localStorage`) with on-demand image previews and SVG poster thumbnails (`GET /api/thumb`) and View Transitions API + spring-physics animations.
- **Real-Time Connected Visitors & SSE Directory Auto-Sync (`GET /api/events`)**: Displays active connected visitors (`N connected`) in the header and automatically refreshes the active folder in real time across all open tabs whenever files or folders are uploaded, created, or deleted.
- **In-App File Preview Viewer with HTTP `206` Byte-Range Seeking**: Preview files directly inside the web app without leaving the page:
  - **PDF Documents**: Embedded in-app PDF viewer.
  - **Images** (`png`, `jpg`, `jpeg`, `gif`, `webp`, `svg`, `avif`, `bmp`, `ico`): High-resolution viewer with click-to-zoom toggle.
  - **Audio Player** (`mp3`, `flac`, `wav`, `ogg`, `m4a`, `aac`): Custom in-app audio player with instant byte-range timeline seeking and `MM:SS` timer.
  - **Video Player** (`mp4`, `webm`, `mov`, `mkv`): Native HTML5 in-app video playback with instant HTTP `206 Partial Content` timeline seeking.
  - **Code & Text** (`txt`, `md`, `rs`, `js`, `ts`, `py`, `go`, `json`, `toml`, `yaml`, `html`, `css`, `sh`, `log`, `csv`): In-app formatted text/code reader.
- **Global Drag-and-Drop Overlay, Recursive Folder Upload & Unified Transfer Tray**:
  - Drag and drop files or entire nested folder trees anywhere onto the browser window (`#global-drop-overlay` + `webkitGetAsEntry` / `webkitdirectory`).
  - Tracks both outbound file/folder uploads and inbound downloads / zero-RAM-buffer streamed ZIP archives inside the Google-Drive-style floating **Transfer Tray** (`0% -> 100%` byte progress with per-item pause/resume and cancel controls).
  - **Resumable chunked uploads**: Files are sent in 4 MB chunks with a per-chunk SHA-256 checksum, so a dropped Wi-Fi connection, a paused transfer, or a reloaded tab continues from the last committed byte instead of starting over. Partial uploads are hidden from listings and expire after 24 hours.
- **Multiple Select & Batch Actions**:
  - Select individual items, use `Shift + Click` for range selection, or toggle **Select All** (with `:indeterminate` state support).
  - Download multiple selected files and folders together as a single streamed `.zip` archive (`POST /api/zip-multi`) or batch-delete selected items when deletion is permitted.
- **Live 60s Bandwidth Chart, LAN Scratchpad & Host Disk Space Guard**: Click the bottom status bar speed/sparkline pill to open the 60-second bandwidth chart popover, view available host disk space (`507 Insufficient Storage` guard), or open the shared **LAN Scratchpad** modal.
- **Cukup Themes & Bilingual UI**: Switch between **System**, **Dark (Cukup Kopi)**, and **Light (Cukup Terang)** appearance modes, and toggle between **English** (default) and **Bahasa Indonesia** in both desktop and web apps.

### WebDAV Network Drive (`/dav`)
- **Mount xshared in Finder, Explorer, Nautilus or iOS Files**: The same shared folders are exposed as a WebDAV endpoint with `PROPFIND`, `GET`, `HEAD`, `PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`, `LOCK` and `UNLOCK`, so the board appears as a native network drive without opening a browser.
- **Connect with the host password**: WebDAV clients use HTTP Basic auth against the same password as the web app (any username works). Read-Only mode blocks writes, deletion still requires **Allow Delete**, and Drop-Box mode disables WebDAV. Mount `https://<LAN_IP>:8787/dav` with:
  - macOS Finder: `Cmd + K` and enter the URL.
  - Windows Explorer: **Map Network Drive** with the URL.
  - Linux Nautilus/Dolphin: **Connect to Server** using `davs://<LAN_IP>:8787/dav`.
  - iOS Files: **Connect to Server** with the URL.

### DLNA / UPnP Media Server (`--dlna`)
- **Play shared video, audio and photos on a TV, VLC, Infuse or Kodi**: A plain-HTTP media server on `http://<LAN_IP>:8200` (configurable) announces itself over SSDP, so DLNA clients list the shared folders as a media library without a browser or certificate trust prompt.
- **Range-enabled streaming with subtitles**: `GET /dlna/media/*` honours `Range` requests for instant seeking, applies the active speed limit and telemetry, and exposes sidecar `.srt` / `.vtt` files to players that understand `CaptionInfoEx`. Symbolic links are never followed.
- **Discovery and auth**: Requires the host password through HTTP Basic when one is set, is disabled in Drop-Box mode, and shares the **Block** list. Enable it in **Settings -> Enable DLNA media server**, or headless with `--dlna` (optionally `--dlna-port <PORT>`). If port `1900` is taken SSDP is skipped and the device URL has to be opened manually.

### Terminal Dashboard (`--tui`)
- **Watch and drive the server over SSH**: `./xshared --tui` opens a **Cukup Kopi** terminal dashboard with the live LAN / `.local` / Public URL, a scannable Unicode QR code rendered as text, a throughput sparkline, the connected device and session list, and scrollable activity logs.
- **Hotkeys**: `[s]` start/stop the HTTPS server, `[m]` cycle access mode, `[t]` toggle the public tunnel, `[u]` switch URL, `[c]` edit the LAN scratchpad, `[x]` revoke, `[b]` block, `[U]` unblock, `[q]` quit. `Tab` moves focus between sessions and logs.
- **One terminal, plenty of space**: The QR panel only appears on terminals tall enough to keep everything readable, and quitting always restores the terminal state.

### Zero-GUI Server Build (`--no-default-features --features tui`)
- **Runs on servers with no display stack**: Building without the `gui` feature drops `eframe` / `egui` / `rfd` / `window-vibrancy` / GTK / X11 / Wayland / audio, so the binary starts on a bare Ubuntu Server, Debian, Raspberry Pi or Docker image with no graphics libraries installed.
- **Prebuilt headless artifacts**: Releases ship `xshared-cli-linux-x86_64` and `xshared-cli-linux-arm64`, which support `--tui`, `--headless`, `--dlna` and the rest of the CLI. Those binaries start the headless HTTPS server by default, so plain `./xshared-cli-linux-x86_64 --dir /srv/files` just works over SSH or in a container.

---

## Quick Start

Download the prebuilt portable executable for your operating system from the [GitHub Releases](https://github.com/mrbvrz/xshared/releases) page:

| Operating System | Architecture | Release Binary Name |
|---|---|---|
| **macOS** (Apple Silicon M1/M2/M3/M4) | `aarch64` (`arm64`) | `xshared-macos-arm64` |
| **macOS** (Intel) | `x86_64` | `xshared-macos-x86_64` |
| **Windows** (64-bit PC) | `x86_64` | `xshared-windows-x86_64.exe` |
| **Windows** (ARM64) | `aarch64` | `xshared-windows-arm64.exe` |
| **Linux** (64-bit) | `x86_64` | `xshared-linux-x86_64` |
| **Linux headless** (64-bit, no GUI libs) | `x86_64` | `xshared-cli-linux-x86_64` |
| **Linux headless** (ARM64, no GUI libs) | `aarch64` | `xshared-cli-linux-arm64` |

### Native Installers
Besides the portable executables, each release ships native packages built by CI:

| Platform | Package | How to install |
|---|---|---|
| **macOS** | `xshared-macos-arm64.dmg`, `xshared-macos-x86_64.dmg` | Open the DMG, drag `xshared.app` into **Applications**. The bundle is ad-hoc signed, so on first launch use **Right-click -> Open**. |
| **Windows** | `xshared-windows-x86_64.msi` | Run the installer. It adds a Start Menu shortcut and a **Share with xshared** entry to the Explorer folder context menu. |
| **Linux (Debian/Ubuntu)** | `xshared_*_amd64.deb` | `sudo apt install ./xshared_*_amd64.deb` |
| **Linux (Fedora/RHEL)** | `xshared-*.x86_64.rpm` | `sudo dnf install ./xshared-*.x86_64.rpm` |
| **Linux (any)** | `xshared-linux-x86_64.AppImage` | `chmod +x` and run. Expects system GTK/X11/Wayland libraries, it does not bundle them. |

The `.deb`, `.rpm` and `.desktop` entry install to `/usr/bin/xshared` with the xshared icon in the hicolor theme.

### 1. macOS (`xshared-macos-arm64` / `xshared-macos-x86_64`)

When a raw binary is downloaded via a web browser, macOS removes the executable bit (`+x`) and attaches a Gatekeeper quarantine flag (`com.apple.quarantine`). Run the following commands once in **Terminal**:

```bash
cd ~/Downloads

# 1. Grant execute permission and clear macOS quarantine attribute
chmod +x xshared-macos-arm64
xattr -d com.apple.quarantine xshared-macos-arm64 2>/dev/null || true

# 2. Launch the desktop app
./xshared-macos-arm64
```

*(Optional)* Install globally so you can launch `xshared` from anywhere:
```bash
sudo mv xshared-macos-arm64 /usr/local/bin/xshared
xshared
```

### 2. Windows (`xshared-windows-x86_64.exe` / `xshared-windows-arm64.exe`)

- **GUI Mode (Double-Click)**:
  1. Download `xshared-windows-x86_64.exe` (or `xshared-windows-arm64.exe`).
  2. Double-click the `.exe` file to launch the desktop app directly (no installation required).
  3. If **Windows Defender SmartScreen** displays *"Windows protected your PC"*, click **More info** -> **Run anyway**.
  4. When **Windows Defender Firewall** prompts for network access, check **Private networks** and click **Allow access** so other devices on your Wi-Fi/LAN can connect.

- **PowerShell / Command Prompt**:
  ```powershell
  cd $HOME\Downloads

  # Launch desktop GUI
  .\xshared-windows-x86_64.exe

  # Or run in headless mode sharing a specific folder
  .\xshared-windows-x86_64.exe --headless --dir "C:\Users\Public\Downloads" --port 8787
  ```

### 3. Linux (`xshared-linux-x86_64`)

Open a terminal in the folder where you downloaded `xshared-linux-x86_64`, grant execute permission, and run it:

```bash
cd ~/Downloads

# 1. Grant execute permission
chmod +x xshared-linux-x86_64

# 2. Launch the desktop app (X11 / Wayland)
./xshared-linux-x86_64
```

*(Optional)* Install to `/usr/local/bin` or `~/.local/bin`:
```bash
sudo mv xshared-linux-x86_64 /usr/local/bin/xshared
xshared
```

> **Linux Firewall Note**: If `ufw` or `firewalld` is active on your Linux machine, allow incoming connections on your chosen port (default `8787/tcp`):
> ```bash
> sudo ufw allow 8787/tcp
> ```

---

### Default Behavior on Startup
By default, `xshared`:
1. Loads your saved configuration (`config.json` / `xshared.json`) or defaults to your system `Downloads` folder and port `8787` (or the next available port in `8787..8887`).
2. Launches the desktop GUI in the **`HTTPS Server Not Started`** state so you can review or change the shared directory and settings first.
3. Starts the encrypted HTTPS server at `https://<YOUR_LAN_IP>:8787` as soon as you click **Start Server** (or immediately on launch when `--headless` is passed).
4. Closing the window while the server is running hides it to the macOS menu bar or the Windows/Linux system tray instead of quitting, so active transfers keep going. Use the tray menu to reopen the window, copy a URL, stop the server, or quit.

> **Note on Trusted Local HTTPS**: `xshared` signs its server certificate with a persistent local Root CA. You can download **Root CA (`.crt`)** or **iOS / macOS Profile (`.mobileconfig`)** directly from the desktop or web Settings to trust `xshared` once across your devices, or choose **Advanced -> Proceed** in your browser on first visit.

---

## CLI & Headless Mode

`xshared` can also run as a headless CLI server on machines or servers without a desktop display:

```bash
# Run in headless HTTPS mode sharing a specific directory on port 9000
./xshared --headless --dir /path/to/folder --port 9000

# Share several folders from different disks as top-level folders on the board
./xshared --headless --dir ~/Downloads --mount /Volumes/ExternalSSD/Media --port 8787

# Enable password protection and allow browser visitors to delete files
./xshared --headless --dir /path/to/folder --port 8787 --password "my-secret" --allow-delete

# Regenerate cross-platform application icon assets (.svg, .png, .icns, .ico)
./xshared --generate-icons
```

| Flag | Description | Default |
|---|---|---|
| `--headless` | Run the HTTPS server in terminal mode without launching the GUI | `false` |
| `--tui` | Open the interactive terminal dashboard (SSH users, headless servers) | `false` |
| `--dir <PATH>` | Path to the local directory to share | System `Downloads` folder |
| `--mount <PATH>` | Additional directory exposed as a top-level virtual folder (repeatable) | Disabled |
| `--port <PORT>` | TCP port for the HTTPS (and auto-redirected HTTP) listener | `8787` |
| `--password <STR>` | Require a password before browser visitors can view or transfer files | Disabled |
| `--access-mode <MODE>` | Permission preset (`read-write`, `read-only`, or `drop-box`) | `read-write` |
| `--read-only` | Shorthand for `--access-mode read-only` | `false` |
| `--drop-box` | Shorthand for `--access-mode drop-box` | `false` |
| `--allow-delete` | Allow authenticated browser visitors to delete files and folders | `false` |
| `--bind-ip <IP>` | Pin advertised LAN / mDNS / TLS SAN address to a specific IPv4 adapter | `auto` |
| `--tunnel <PROVIDER>` | Start a public HTTPS tunnel (`cloudflare`, `ngrok`, or `pinggy`) | Disabled |
| `--dlna` | Start the DLNA / UPnP media server on plain HTTP for TVs, VLC, Infuse and Kodi | `false` |
| `--dlna-port <PORT>` | TCP port for the DLNA media server (must differ from `--port`) | `8200` |
| `--portable-config` | Store and load settings from `xshared.json` next to the executable instead of OS config dir | `false` |
| `--generate-icons` | Generate `.svg`, `.png`, `.icns`, and `.ico` icon assets in `assets/icons/` | `false` |

---

## Building from Source

### Prerequisites
- **Rust** `1.80+` (`rustup` stable toolchain)
- **Linux only** (system development headers for `eframe` / `rfd`):
  ```bash
  sudo apt-get update
  sudo apt-get install -y libgtk-3-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libssl-dev
  ```

### Compile Optimized Portable Binary
```bash
git clone https://github.com/mrbvrz/xshared.git
cd xshared
cargo build --release
```

The single-file portable binary will be generated at:
- **macOS / Linux**: `target/release/xshared`
- **Windows**: `target\release\xshared.exe`

### Compile a Zero-GUI Server Binary
```bash
# No egui, GTK, X11, Wayland or audio dependencies
cargo build --release --no-default-features --features tui
```
Cargo features: `gui` (desktop front end, on by default), `tui` (terminal dashboard, on by default). `default = ["gui", "tui"]`, so a normal `cargo build --release` still ships both.

The release profile in `Cargo.toml` is preconfigured with `opt-level = "z"`, full LTO (`lto = true`), `codegen-units = 1`, `panic = "abort"`, and symbol stripping (`strip = true`) for a compact standalone executable (~6.2 MB).

---

## API Endpoints

All endpoints are served over HTTPS on the active port:

| Method | Path | Description |
|---|---|---|
| `GET` | `/` | Serves the embedded full-width mobile-first web application |
| `POST` | `/api/login` | Authenticates password and sets `HttpOnly; Secure; SameSite=Strict` session cookie |
| `POST` | `/api/logout` | Invalidates the active session token and clears the session cookie |
| `GET` | `/api/list?path=<rel>` | Lists folders and files inside the relative directory path (plus `free_disk_bytes`) |
| `GET` | `/api/stats` | Returns live upload/download transfer rates (`KB/s`), speed limit, `connected_visitors`, and `free_disk_bytes` |
| `GET` | `/api/events` | Server-Sent Events (SSE) stream for real-time connected visitor counts and live `fs_change` directory auto-sync |
| `GET` | `/api/clipboard` | Retrieves the shared bidirectional LAN text scratchpad content and timestamp |
| `POST` | `/api/clipboard` | Updates the shared LAN text scratchpad (`{ "text": "..." }`, up to 256 KB) |
| `GET` | `/api/qr?url=<https_url>` | Renders a crisp SVG QR code for the given LAN, `.local`, or public tunnel URL |
| `GET` | `/api/ca.crt` | Downloads the persistent local Root CA certificate (`xshared-root-ca.crt`) |
| `GET` | `/api/ca.mobileconfig` | Downloads the Apple iOS / iPadOS / macOS Root CA configuration profile |
| `GET` | `/api/sessions` | Lists connected client sessions, device labels, IP addresses, and transfer totals |
| `POST` | `/api/sessions/revoke` | Revokes a client session and optionally blocks or unblocks its IP address |
| `POST` | `/api/upload?path=<rel>` | Streams multipart file and recursive folder uploads with `507 Insufficient Storage` guard and speed throttling |
| `POST` | `/api/upload/init` | Starts or resumes a chunked upload (`{ upload_id, path, name, size }`) and returns the committed `offset` |
| `PUT` | `/api/upload/chunk?id=<id>&offset=<n>&checksum=<sha256>` | Appends one chunk (max 64 MB) at `offset`; a stale offset returns `409` with the real offset |
| `POST` | `/api/upload/complete?id=<id>` | Verifies the declared size and moves the partial file into place under a non-clobbering name |
| `POST` | `/api/mkdir` | Creates a new subdirectory inside the current relative path |
| `GET` | `/api/view?path=<rel>` | Streams a file inline for in-app preview with HTTP `206 Partial Content` byte-range seeking and CSP sandbox protection |
| `GET` | `/api/thumb?path=<rel>` | Serves on-demand image previews or lightweight SVG poster thumbnails for Tile View |
| `GET` | `/api/download?path=<rel>` | Streams a file as an attachment with HTTP `206 Partial Content` byte-range resume, `Content-Length`, and speed throttling |
| `GET` | `/api/zip?path=<rel>` | Compresses a directory into a `.zip` archive via zero-RAM-buffer temp-file streaming with exact `Content-Length` |
| `POST` | `/api/zip-multi` | Compresses multiple selected files/folders (`{ "paths": [...] }`) into a single streamed `.zip` |
| `DELETE` | `/api/delete?path=<rel>` | Deletes a file or folder (requires `allow_delete` enabled on the host) |
| `*` | `/dav/*` | WebDAV endpoint for mounting the shared folders in Finder, Explorer, Nautilus or iOS Files (Basic auth with the host password) |
| `GET` | `/dlna/device.xml` | DLNA device description plus the ContentDirectory and ConnectionManager service list |
| `POST` | `/dlna/control/ContentDirectory` | SOAP `Browse` (`BrowseDirectChildren` / `BrowseMetadata`) returning DIDL-Lite containers and media items |
| `POST` | `/dlna/control/ConnectionManager` | SOAP `GetProtocolInfo` advertising the served MIME types |
| `GET` | `/dlna/media/*` | Streams a media file with HTTP `206` range seeking, DLNA headers, telemetry and the active speed limit |

---

## License

Released under the [MIT License](LICENSE).
