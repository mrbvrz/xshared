use std::collections::HashSet;
use std::io::Write;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::UNIX_EPOCH;

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Json, Response},
    routing::{delete, get, post},
    Router,
};
use chrono::Local;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

const INDEX_HTML: &str = include_str!("../assets/index.html");
const UNCUT_WOFF2: &[u8] = include_bytes!("../assets/fonts/UncutSans-Variable.woff2");
const APP_ICON_SVG: &str = include_str!("../assets/icons/app-icon.svg");
const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icons/app-icon.png");

#[derive(Clone)]
pub struct ServerConfig {
    pub shared_dir: PathBuf,
    pub port: u16,
    pub password: Option<String>,
    pub allow_delete: bool,
}

#[derive(Clone, Debug)]
pub struct AccessLogEntry {
    pub timestamp: String,
    pub action: String,
    pub detail: String,
}

pub struct SharedServerState {
    pub config: RwLock<ServerConfig>,
    pub sessions: RwLock<HashSet<String>>,
    pub logs: RwLock<Vec<AccessLogEntry>>,
}

impl SharedServerState {
    pub fn new(config: ServerConfig) -> Arc<Self> {
        Arc::new(Self {
            config: RwLock::new(config),
            sessions: RwLock::new(HashSet::new()),
            logs: RwLock::new(Vec::new()),
        })
    }

    pub fn push_log(&self, action: impl Into<String>, detail: impl Into<String>) {
        if let Ok(mut logs) = self.logs.write() {
            logs.push(AccessLogEntry {
                timestamp: Local::now().format("%H:%M:%S").to_string(),
                action: action.into(),
                detail: detail.into(),
            });
            if logs.len() > 250 {
                logs.remove(0);
            }
        }
    }
}

pub fn detect_lan_ip() -> String {
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = socket.local_addr() {
                if let IpAddr::V4(ipv4) = addr.ip() {
                    if !ipv4.is_loopback() {
                        return ipv4.to_string();
                    }
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

pub async fn run_http_server(
    state: Arc<SharedServerState>,
    port: u16,
    shutdown_rx: oneshot::Receiver<()>,
) -> Result<(), String> {
    let app = Router::new()
        .route("/", get(serve_index))
        .route("/assets/fonts/UncutSans-Variable.woff2", get(serve_font))
        .route("/assets/icons/app-icon.svg", get(serve_icon_svg))
        .route("/assets/icons/app-icon.png", get(serve_icon_png))
        .route("/api/login", post(api_login))
        .route("/api/logout", post(api_logout))
        .route("/api/list", get(api_list))
        .route("/api/upload", post(api_upload))
        .route("/api/mkdir", post(api_mkdir))
        .route("/api/download", get(api_download))
        .route("/api/view", get(api_view))
        .route("/api/zip", get(api_zip))
        .route("/api/delete", delete(api_delete))
        // Allow up to 20 GB file uploads over local network
        .layer(DefaultBodyLimit::max(20 * 1024 * 1024 * 1024))
        .with_state(state.clone());

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Gagal membuka port {}: {}", port, e))?;

    state.push_log("SERVER", format!("Server HTTP aktif pada 0.0.0.0:{}", port));

    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = shutdown_rx.await;
        })
        .await
        .map_err(|e| format!("Kesalahan server HTTP: {}", e))
}

async fn serve_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn serve_font() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "font/woff2"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        UNCUT_WOFF2,
    )
}

async fn serve_icon_svg() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        APP_ICON_SVG,
    )
}

async fn serve_icon_png() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        APP_ICON_PNG,
    )
}

fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    let cookie_str = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in cookie_str.split(';') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix("xshared_session=") {
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn is_authenticated(state: &SharedServerState, headers: &HeaderMap) -> bool {
    let required_pw = {
        let cfg = state.config.read().unwrap();
        cfg.password.clone().filter(|p| !p.is_empty())
    };

    if required_pw.is_none() {
        return true;
    }

    if let Some(token) = extract_session_token(headers) {
        if let Ok(sessions) = state.sessions.read() {
            return sessions.contains(&token);
        }
    }
    false
}

fn unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({
            "error": "Sesi membutuhkan autentikasi kata sandi."
        })),
    )
        .into_response()
}

fn sanitize_subpath(raw: &str) -> Result<PathBuf, &'static str> {
    let normalized = raw.replace('\\', "/");
    let mut clean = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(segment) => clean.push(segment),
            Component::CurDir => {}
            Component::RootDir => {}
            Component::ParentDir | Component::Prefix(_) => {
                return Err("Jalur direktori tidak diizinkan.");
            }
        }
    }
    Ok(clean)
}

fn resolve_safe_path(root: &Path, raw_subpath: &str) -> Result<(PathBuf, PathBuf), String> {
    let canonical_root = std::fs::canonicalize(root)
        .map_err(|e| format!("Folder utama tidak dapat diakses: {}", e))?;
    let rel = sanitize_subpath(raw_subpath).map_err(|e| e.to_string())?;
    let target = canonical_root.join(&rel);

    if target.exists() {
        let canonical_target = std::fs::canonicalize(&target)
            .map_err(|e| format!("Gagal membaca jalur berkas: {}", e))?;
        if !canonical_target.starts_with(&canonical_root) {
            return Err("Akses di luar folder yang dibagikan ditolak.".to_string());
        }
        Ok((canonical_root, canonical_target))
    } else {
        Ok((canonical_root, target))
    }
}

#[derive(Deserialize)]
struct LoginRequest {
    password: String,
}

async fn api_login(
    State(state): State<Arc<SharedServerState>>,
    Json(payload): Json<LoginRequest>,
) -> Response {
    let expected = {
        let cfg = state.config.read().unwrap();
        cfg.password.clone().unwrap_or_default()
    };

    if expected.is_empty() || payload.password == expected {
        let token = Uuid::new_v4().to_string();
        if let Ok(mut sessions) = state.sessions.write() {
            sessions.insert(token.clone());
        }
        state.push_log("AUTH", "Pengguna berhasil masuk melalui browser");
        let cookie = format!(
            "xshared_session={}; Path=/; HttpOnly; SameSite=Lax; Max-Age=86400",
            token
        );
        (
            StatusCode::OK,
            [(header::SET_COOKIE, cookie)],
            Json(serde_json::json!({ "ok": true })),
        )
            .into_response()
    } else {
        state.push_log("AUTH-GAGAL", "Percobaan masuk dengan kata sandi salah");
        (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Kata sandi tidak sesuai." })),
        )
            .into_response()
    }
}

async fn api_logout(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Some(token) = extract_session_token(&headers) {
        if let Ok(mut sessions) = state.sessions.write() {
            sessions.remove(&token);
        }
    }
    state.push_log("AUTH", "Pengguna keluar dari sesi browser");
    let cookie = "xshared_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0";
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct PathQuery {
    #[serde(default)]
    path: String,
}

#[derive(Serialize)]
struct FileEntryDto {
    name: String,
    rel_path: String,
    is_dir: bool,
    size: u64,
    modified_unix: u64,
}

#[derive(Serialize)]
struct ListResponseDto {
    root_name: String,
    current_path: String,
    password_enabled: bool,
    allow_delete: bool,
    entries: Vec<FileEntryDto>,
}

async fn api_list(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let (shared_dir, password_enabled, allow_delete) = {
        let cfg = state.config.read().unwrap();
        (
            cfg.shared_dir.clone(),
            cfg.password.as_ref().map(|p| !p.is_empty()).unwrap_or(false),
            cfg.allow_delete,
        )
    };

    let (canonical_root, target_dir) = match resolve_safe_path(&shared_dir, &query.path) {
        Ok(paths) => paths,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };

    if !target_dir.exists() || !target_dir.is_dir() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Direktori tidak ditemukan." })),
        )
            .into_response();
    }

    let mut entries = Vec::new();
    let read_dir = match std::fs::read_dir(&target_dir) {
        Ok(rd) => rd,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": format!("Gagal membaca direktori: {}", e) })),
            )
                .into_response()
        }
    };

    for item in read_dir.flatten() {
        let file_name = item.file_name().to_string_lossy().to_string();
        if file_name == ".DS_Store" {
            continue;
        }
        let metadata = match item.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let is_dir = metadata.is_dir();
        let size = if is_dir { 0 } else { metadata.len() };
        let modified_unix = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let full_path = item.path();
        let rel_path = full_path
            .strip_prefix(&canonical_root)
            .unwrap_or(&full_path)
            .to_string_lossy()
            .replace('\\', "/");

        entries.push(FileEntryDto {
            name: file_name,
            rel_path,
            is_dir,
            size,
            modified_unix,
        });
    }

    entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });

    let root_name = shared_dir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| shared_dir.display().to_string());

    let clean_current = sanitize_subpath(&query.path)
        .unwrap_or_default()
        .to_string_lossy()
        .replace('\\', "/");

    (
        StatusCode::OK,
        Json(ListResponseDto {
            root_name,
            current_path: clean_current,
            password_enabled,
            allow_delete,
            entries,
        }),
    )
        .into_response()
}

async fn api_upload(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
    mut multipart: Multipart,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let shared_dir = { state.config.read().unwrap().shared_dir.clone() };
    let (_, target_dir) = match resolve_safe_path(&shared_dir, &query.path) {
        Ok(paths) => paths,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };

    if !target_dir.exists() || !target_dir.is_dir() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Folder tujuan unggahan tidak ditemukan." })),
        )
            .into_response();
    }

    let mut saved_files = Vec::new();

    while let Ok(Some(mut field)) = multipart.next_field().await {
        let raw_name = match field.file_name() {
            Some(n) if !n.trim().is_empty() => n.trim().to_string(),
            _ => continue,
        };

        // Ensure only the base filename is used across Windows and Unix clients
        let normalized_name = raw_name.replace('\\', "/");
        let safe_name = match Path::new(&normalized_name).file_name() {
            Some(n) => n.to_string_lossy().to_string(),
            None => continue,
        };

        let dest_path = unique_destination_path(&target_dir, &safe_name);
        let final_name = dest_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();

        let mut file = match tokio::fs::File::create(&dest_path).await {
            Ok(f) => f,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "error": format!("Gagal menyimpan berkas {}: {}", final_name, e)
                    })),
                )
                    .into_response()
            }
        };

        let mut total_bytes: u64 = 0;
        while let Ok(Some(chunk)) = field.chunk().await {
            total_bytes += chunk.len() as u64;
            if let Err(e) = file.write_all(&chunk).await {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "error": format!("Gagal menulis data berkas {}: {}", final_name, e)
                    })),
                )
                    .into_response();
            }
        }

        let _ = file.flush().await;
        state.push_log(
            "UNGGAH",
            format!("{} ({} byte) disimpan ke folder", final_name, total_bytes),
        );
        saved_files.push(final_name);
    }

    if saved_files.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Tidak ada berkas valid yang diterima." })),
        )
            .into_response();
    }

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "uploaded": saved_files
        })),
    )
        .into_response()
}

fn unique_destination_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }

    let stem = Path::new(filename)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| filename.to_string());
    let ext = Path::new(filename)
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();

    for idx in 1..10_000 {
        let numbered = dir.join(format!("{}-{}{}", stem, idx, ext));
        if !numbered.exists() {
            return numbered;
        }
    }
    dir.join(format!("{}-{}", Uuid::new_v4(), filename))
}

#[derive(Deserialize)]
struct MkdirRequest {
    path: String,
    name: String,
}

async fn api_mkdir(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Json(payload): Json<MkdirRequest>,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let trimmed = payload.name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed == "."
        || trimmed == ".."
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Nama folder tidak valid." })),
        )
            .into_response();
    }

    let shared_dir = { state.config.read().unwrap().shared_dir.clone() };
    let (_, parent_dir) = match resolve_safe_path(&shared_dir, &payload.path) {
        Ok(paths) => paths,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };

    let new_dir = parent_dir.join(trimmed);
    if new_dir.exists() {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "Folder dengan nama tersebut sudah ada." })),
        )
            .into_response();
    }

    if let Err(e) = std::fs::create_dir(&new_dir) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Gagal membuat folder: {}", e) })),
        )
            .into_response();
    }

    state.push_log("FOLDER-BARU", format!("Membuat folder {}", trimmed));
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response()
}

async fn api_download(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    serve_file_common(state, headers, query.path, true).await
}

async fn api_view(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    serve_file_common(state, headers, query.path, false).await
}

async fn serve_file_common(
    state: Arc<SharedServerState>,
    headers: HeaderMap,
    rel_path: String,
    as_attachment: bool,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let shared_dir = { state.config.read().unwrap().shared_dir.clone() };
    let (_, target_file) = match resolve_safe_path(&shared_dir, &rel_path) {
        Ok(paths) => paths,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };

    if !target_file.exists() || !target_file.is_file() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Berkas tidak ditemukan." })),
        )
            .into_response();
    }

    let file = match tokio::fs::File::open(&target_file).await {
        Ok(f) => f,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": format!("Gagal membuka berkas: {}", e) })),
            )
                .into_response()
        }
    };

    let file_name = target_file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    let mime = mime_guess::from_path(&target_file).first_or_octet_stream();
    let disposition = if as_attachment {
        format!(
            "attachment; filename=\"{}\"; filename*=UTF-8''{}",
            file_name.replace('"', ""),
            urlencoding::encode(&file_name)
        )
    } else {
        format!(
            "inline; filename=\"{}\"; filename*=UTF-8''{}",
            file_name.replace('"', ""),
            urlencoding::encode(&file_name)
        )
    };

    state.push_log(
        if as_attachment { "UNDUH" } else { "LIHAT" },
        file_name,
    );

    let stream = ReaderStream::new(file);
    let body = Body::from_stream(stream);

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime.as_ref())
        .header(header::CONTENT_DISPOSITION, disposition)
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn api_zip(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let shared_dir = { state.config.read().unwrap().shared_dir.clone() };
    let (_, target_dir) = match resolve_safe_path(&shared_dir, &query.path) {
        Ok(paths) => paths,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };

    if !target_dir.exists() || !target_dir.is_dir() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Folder tidak ditemukan." })),
        )
            .into_response();
    }

    let folder_name = target_dir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "xshared-archive".to_string());

    let dir_clone = target_dir.clone();
    let zip_bytes = match tokio::task::spawn_blocking(move || create_zip_archive(&dir_clone)).await
    {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(e)) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": e })),
            )
                .into_response()
        }
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": format!("Kesalahan tugas ZIP: {}", e) })),
            )
                .into_response()
        }
    };

    state.push_log("UNDUH-ZIP", format!("{}.zip", folder_name));

    let disposition = format!(
        "attachment; filename=\"{}.zip\"; filename*=UTF-8''{}.zip",
        folder_name.replace('"', ""),
        urlencoding::encode(&folder_name)
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_DISPOSITION, disposition)
        .body(Body::from(zip_bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn create_zip_archive(dir: &Path) -> Result<Vec<u8>, String> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buffer);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);

        let read_dir =
            std::fs::read_dir(dir).map_err(|e| format!("Gagal membaca folder: {}", e))?;

        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.is_file() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name == ".DS_Store" {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&path) {
                    zip.start_file(name, options)
                        .map_err(|e| format!("Gagal menambahkan berkas ke ZIP: {}", e))?;
                    zip.write_all(&bytes)
                        .map_err(|e| format!("Gagal menulis isi ZIP: {}", e))?;
                }
            }
        }
        zip.finish()
            .map_err(|e| format!("Gagal menyelesaikan berkas ZIP: {}", e))?;
    }
    Ok(buffer.into_inner())
}

async fn api_delete(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    Query(query): Query<PathQuery>,
) -> Response {
    if !is_authenticated(&state, &headers) {
        return unauthorized_response();
    }

    let (shared_dir, allow_delete) = {
        let cfg = state.config.read().unwrap();
        (cfg.shared_dir.clone(), cfg.allow_delete)
    };

    if !allow_delete {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": "Penghapusan berkas dinonaktifkan oleh pemilik server desktop."
            })),
        )
            .into_response();
    }

    if query.path.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Tidak dapat menghapus folder utama." })),
        )
            .into_response();
    }

    let (canonical_root, target) = match resolve_safe_path(&shared_dir, &query.path) {
        Ok(paths) => paths,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response()
        }
    };

    if target == canonical_root || !target.exists() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Berkas atau folder tidak ditemukan." })),
        )
            .into_response();
    }

    let name = target
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    let res = if target.is_dir() {
        std::fs::remove_dir_all(&target)
    } else {
        std::fs::remove_file(&target)
    };

    if let Err(e) = res {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Gagal menghapus {}: {}", name, e) })),
        )
            .into_response();
    }

    state.push_log("HAPUS", format!("Menghapus {}", name));
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response()
}
