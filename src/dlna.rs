//! Minimal DLNA / UPnP media server.
//!
//! A plain-HTTP listener serves the device and service descriptions, a SOAP
//! `ContentDirectory` implementation that maps the shared folders to DIDL-Lite,
//! and range-enabled media streaming. A separate SSDP thread announces the
//! device on the LAN so VLC, Infuse, Kodi and smart TVs can discover it.
//!
//! DLNA has no login flow, so requests are guarded the same way as WebDAV: the
//! host password is required through HTTP Basic when one is configured.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::oneshot;
use tokio_util::io::ReaderStream;

use crate::server::{
    basic_auth_password, constant_time_eq, escape_svg_text, extract_client_ip,
    extract_user_agent, is_authenticated, parse_byte_range, resolve_virtual_path, AccessMode,
    ByteCountingReader, ParsedByteRange, SharedServerState,
};

const DEVICE_TYPE: &str = "urn:schemas-upnp-org:device:MediaServer:1";
const CONTENT_DIRECTORY: &str = "urn:schemas-upnp-org:service:ContentDirectory:1";
const CONNECTION_MANAGER: &str = "urn:schemas-upnp-org:service:ConnectionManager:1";
const SSDP_MULTICAST: &str = "239.255.255.250:1900";
const SSDP_MAX_AGE: u32 = 1800;
const MEDIA_CONTENT_FEATURES: &str =
    "DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000";
const MAX_BROWSE_RESULTS: usize = 1000;

/// Handle to the SSDP announce/respond thread; dropping it sends `ssdp:byebye`.
pub struct SsdpHandle {
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl SsdpHandle {
    pub fn stop(mut self) {
        self.signal_stop();
    }

    fn signal_stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for SsdpHandle {
    fn drop(&mut self) {
        self.signal_stop();
    }
}

pub async fn run_http_server(
    state: Arc<SharedServerState>,
    port: u16,
    shutdown: oneshot::Receiver<()>,
) -> Result<(), String> {
    if state
        .config
        .read()
        .map(|cfg| cfg.access_mode == AccessMode::DropBox)
        .unwrap_or(false)
    {
        state.push_log("DLNA", "DLNA is disabled in Drop-Box mode");
        return Ok(());
    }
    let app = Router::new()
        .route("/dlna/device.xml", get(device_xml))
        .route("/dlna/ContentDirectory.xml", get(content_directory_scpd))
        .route("/dlna/ConnectionManager.xml", get(connection_manager_scpd))
        .route("/dlna/control/ContentDirectory", post(browse))
        .route("/dlna/control/ConnectionManager", post(get_protocol_info))
        .route("/dlna/media/{*path}", get(media).head(media))
        .with_state(state.clone());

    // Honour the bind address the user picked for the HTTPS listener so DLNA
    // never widens exposure beyond it.
    let bind_ip = state
        .config
        .read()
        .ok()
        .and_then(|cfg| cfg.bind_ip.clone())
        .unwrap_or_else(|| "0.0.0.0".to_string());
    let listener = tokio::net::TcpListener::bind((bind_ip.as_str(), port))
        .await
        .map_err(|e| format!("Failed to bind DLNA port {}: {}", port, e))?;
    let ip = state.advertised_ip();
    state.push_log(
        "DLNA",
        format!(
            "DLNA media server listening on http://{}:{}/dlna/device.xml",
            ip, port
        ),
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown.await;
        })
        .await
        .map_err(|e| format!("DLNA server error: {}", e))
}

/// Starts the SSDP responder. Returns `None` when port 1900 or the LAN
/// multicast group is unavailable; discovery then has to be manual.
pub fn spawn_ssdp(state: Arc<SharedServerState>) -> Option<SsdpHandle> {
    if state
        .config
        .read()
        .map(|cfg| cfg.access_mode == AccessMode::DropBox)
        .unwrap_or(false)
    {
        return None;
    }
    let ip: Ipv4Addr = state.advertised_ip().parse().ok()?;
    if ip.is_loopback() {
        state.push_log(
            "DLNA",
            "SSDP skipped: no LAN IPv4 address, use the device URL manually",
        );
        return None;
    }
    let port = state
        .config
        .read()
        .map(|cfg| cfg.dlna_port)
        .unwrap_or(8200);
    let udn = device_udn(&state);
    let location = format!("http://{}:{}/dlna/device.xml", ip, port);
    let friendly_name = device_friendly_name(&state);
    let friendly_name_log = friendly_name.clone();
    let udn_log = udn.clone();
    let server = ssdp_server_header();

    let socket = match build_ssdp_socket(ip) {
        Ok(socket) => socket,
        Err(e) => {
            state.push_log("DLNA", format!("SSDP unavailable: {}", e));
            return None;
        }
    };

    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let join = std::thread::spawn(move || {
        let mut last_alive = Instant::now() - Duration::from_secs(SSDP_MAX_AGE as u64 + 1);
        let mut buf = [0u8; 2048];
        loop {
            if stop_thread.load(Ordering::SeqCst) {
                send_notify(&socket, &location, &udn, &server, &friendly_name, false);
                break;
            }
            match socket.recv_from(&mut buf) {
                Ok((len, from)) => {
                    let request = String::from_utf8_lossy(&buf[..len]);
                    if is_m_search(&request) {
                        for target in search_targets(request_header(&request, "st").as_deref()) {
                            send_search_response(
                                &socket, from, &location, &udn, &server, &target,
                            );
                        }
                    }
                }
                Err(_) => {}
            }
            if last_alive.elapsed() >= Duration::from_secs(SSDP_MAX_AGE as u64) {
                send_notify(&socket, &location, &udn, &server, &friendly_name, true);
                last_alive = Instant::now();
            }
        }
    });

    state.push_log(
        "DLNA",
        format!(
            "SSDP announcing \"{}\" on {} as {}",
            friendly_name_log, SSDP_MULTICAST, udn_log
        ),
    );
    Some(SsdpHandle {
        stop,
        join: Some(join),
    })
}

fn build_ssdp_socket(ip: Ipv4Addr) -> std::io::Result<UdpSocket> {
    // Reuse the address before binding so another DLNA server (or a second
    // xshared instance) does not make discovery fail outright.
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )?;
    socket.set_reuse_address(true)?;
    let bind_addr: SocketAddr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 1900));
    socket.bind(&bind_addr.into())?;
    let socket: UdpSocket = socket.into();
    socket.join_multicast_v4(&Ipv4Addr::new(239, 255, 255, 250), &ip)?;
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    socket.set_multicast_loop_v4(true)?;
    Ok(socket)
}

fn device_udn(state: &SharedServerState) -> String {
    let seed = state
        .config
        .read()
        .map(|cfg| {
            format!(
                "xshared-{}:{}",
                cfg.primary_root().display(),
                cfg.dlna_port
            )
        })
        .unwrap_or_else(|_| "xshared".to_string());
    format!(
        "uuid:{}",
        uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, seed.as_bytes())
    )
}

fn device_friendly_name(state: &SharedServerState) -> String {
    let root = state
        .config
        .read()
        .map(|cfg| cfg.primary_root())
        .unwrap_or_else(|_| PathBuf::from("."));
    let label = root
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "Shared".to_string());
    format!("xshared · {}", label)
}

fn ssdp_server_header() -> String {
    format!(
        "{}/{} UPnP/1.0 xshared/{}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        env!("CARGO_PKG_VERSION")
    )
}

fn is_m_search(request: &str) -> bool {
    request.starts_with("M-SEARCH")
        && request
            .to_ascii_lowercase()
            .contains("ssdp:discover")
}

fn request_header(request: &str, name: &str) -> Option<String> {
    request.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if key.trim().eq_ignore_ascii_case(name) {
            Some(value.trim().to_string())
        } else {
            None
        }
    })
}

/// Search targets answered for a `M-SEARCH`. `ssdp:all` needs one reply per
/// device and service, otherwise the media server does not show up.
fn search_targets(st: Option<&str>) -> Vec<String> {
    let st = st.unwrap_or("ssdp:all").trim();
    if st.eq_ignore_ascii_case("ssdp:all") {
        return vec![
            "upnp:rootdevice".to_string(),
            DEVICE_TYPE.to_string(),
            CONTENT_DIRECTORY.to_string(),
            CONNECTION_MANAGER.to_string(),
        ];
    }
    if st.eq_ignore_ascii_case("upnp:rootdevice")
        || st.eq_ignore_ascii_case(DEVICE_TYPE)
        || st.eq_ignore_ascii_case(CONTENT_DIRECTORY)
        || st.eq_ignore_ascii_case(CONNECTION_MANAGER)
    {
        return vec![st.to_string()];
    }
    Vec::new()
}

fn send_search_response(
    socket: &UdpSocket,
    to: SocketAddr,
    location: &str,
    udn: &str,
    server: &str,
    target: &str,
) {
    let usn = format!("{}::{}", udn, target);
    let message = format!(
        "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age={}\r\nEXT:\r\nLOCATION: {}\r\nSERVER: {}\r\nST: {}\r\nUSN: {}\r\n\r\n",
        SSDP_MAX_AGE, location, server, target, usn
    );
    let _ = socket.send_to(message.as_bytes(), to);
}

fn send_notify(
    socket: &UdpSocket,
    location: &str,
    udn: &str,
    server: &str,
    friendly_name: &str,
    alive: bool,
) {
    let nts = if alive { "ssdp:alive" } else { "ssdp:byebye" };
    let mut targets = vec!["upnp:rootdevice", DEVICE_TYPE, CONTENT_DIRECTORY, CONNECTION_MANAGER];
    targets.push("uuid");
    for target in targets {
        let (nt, usn) = if target == "uuid" {
            ("uuid", udn.to_string())
        } else {
            (target, format!("{}::{}", udn, target))
        };
        let extra = if alive {
            format!(
                "CACHE-CONTROL: max-age={}\r\nLOCATION: {}\r\nSERVER: {}\r\n",
                SSDP_MAX_AGE, location, server
            )
        } else {
            String::new()
        };
        let message = format!(
            "NOTIFY * HTTP/1.1\r\nHOST: {}\r\nNT: {}\r\nNTS: {}\r\nUSN: {}\r\n{}X-FRIENDLY-NAME: {}\r\n\r\n",
            SSDP_MULTICAST, nt, nts, usn, extra, friendly_name
        );
        let _ = socket.send_to(message.as_bytes(), SSDP_MULTICAST);
    }
}

async fn device_xml(State(state): State<Arc<SharedServerState>>) -> Response {
    let web_port = match state.config.read() {
        Ok(cfg) => cfg.port,
        Err(_) => 8787,
    };
    let ip = state.advertised_ip();
    let friendly_name = escape_svg_text(&device_friendly_name(&state));
    let udn = device_udn(&state);
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
<root xmlns=\"urn:schemas-upnp-org:device-1-0\" xmlns:dlna=\"urn:schemas-dlna-org:device-1-0\">\
<specVersion><major>1</major><minor>0</minor></specVersion>\
<device>\
<deviceType>{}</deviceType>\
<friendlyName>{}</friendlyName>\
<manufacturer>xshared</manufacturer>\
<manufacturerURL>https://github.com/mrbvrz/xshared</manufacturerURL>\
<modelDescription>xshared portable media server</modelDescription>\
<modelName>xshared</modelName>\
<modelNumber>{}</modelNumber>\
<serialNumber>{}</serialNumber>\
<UDN>{}</UDN>\
<dlna:X_DLNADOC>DMS-1.50</dlna:X_DLNADOC>\
<presentationURL>https://{}:{}/</presentationURL>\
<serviceList>\
<service><serviceType>{}</serviceType><serviceId>urn:upnp-org:serviceId:ContentDirectory</serviceId>\
<SCPDURL>/dlna/ContentDirectory.xml</SCPDURL>\
<controlURL>/dlna/control/ContentDirectory</controlURL>\
<eventSubURL>/dlna/event/ContentDirectory</eventSubURL></service>\
<service><serviceType>{}</serviceType><serviceId>urn:upnp-org:serviceId:ConnectionManager</serviceId>\
<SCPDURL>/dlna/ConnectionManager.xml</SCPDURL>\
<controlURL>/dlna/control/ConnectionManager</controlURL>\
<eventSubURL>/dlna/event/ConnectionManager</eventSubURL></service>\
</serviceList>\
</device>\
</root>",
        DEVICE_TYPE,
        friendly_name,
        env!("CARGO_PKG_VERSION"),
        udn.trim_start_matches("uuid:"),
        udn,
        ip,
        web_port,
        CONTENT_DIRECTORY,
        CONNECTION_MANAGER,
    );
    xml_response(xml)
}

fn xml_response(xml: impl Into<String>) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/xml; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        xml.into(),
    )
        .into_response()
}

async fn content_directory_scpd() -> Response {
    xml_response(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<scpd xmlns=\"urn:schemas-upnp-org:service-1-0\">\
<specVersion><major>1</major><minor>0</minor></specVersion>\
<actionList>\
<action><name>Browse</name><argumentList>\
<argument><name>ObjectID</name><direction>in</direction><relatedStateVariable>A_ARG_TYPE_ObjectID</relatedStateVariable></argument>\
<argument><name>BrowseFlag</name><direction>in</direction><relatedStateVariable>A_ARG_TYPE_BrowseFlag</relatedStateVariable></argument>\
<argument><name>Filter</name><direction>in</direction><relatedStateVariable>A_ARG_TYPE_Filter</relatedStateVariable></argument>\
<argument><name>StartingIndex</name><direction>in</direction><relatedStateVariable>A_ARG_TYPE_Index</relatedStateVariable></argument>\
<argument><name>RequestedCount</name><direction>in</direction><relatedStateVariable>A_ARG_TYPE_Count</relatedStateVariable></argument>\
<argument><name>SortCriteria</name><direction>in</direction><relatedStateVariable>A_ARG_TYPE_SortCriteria</relatedStateVariable></argument>\
<argument><name>Result</name><direction>out</direction><relatedStateVariable>A_ARG_TYPE_Result</relatedStateVariable></argument>\
<argument><name>NumberReturned</name><direction>out</direction><relatedStateVariable>A_ARG_TYPE_Count</relatedStateVariable></argument>\
<argument><name>TotalMatches</name><direction>out</direction><relatedStateVariable>A_ARG_TYPE_Count</relatedStateVariable></argument>\
<argument><name>UpdateID</name><direction>out</direction><relatedStateVariable>A_ARG_TYPE_UpdateID</relatedStateVariable></argument>\
</argumentList></action>\
<action><name>GetSearchCapabilities</name><argumentList><argument><name>SearchCaps</name><direction>out</direction><relatedStateVariable>SearchCapabilities</relatedStateVariable></argument></argumentList></action>\
<action><name>GetSortCapabilities</name><argumentList><argument><name>SortCaps</name><direction>out</direction><relatedStateVariable>SortCapabilities</relatedStateVariable></argument></argumentList></action>\
<action><name>GetSystemUpdateID</name><argumentList><argument><name>Id</name><direction>out</direction><relatedStateVariable>SystemUpdateID</relatedStateVariable></argument></argumentList></action>\
</actionList>\
<serviceStateTable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_ObjectID</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_Result</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_BrowseFlag</name><dataType>string</dataType><allowedValueList><allowedValue>BrowseMetadata</allowedValue><allowedValue>BrowseDirectChildren</allowedValue></allowedValueList></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_Filter</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_SortCriteria</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_Index</name><dataType>ui4</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_Count</name><dataType>ui4</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_UpdateID</name><dataType>ui4</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>SearchCapabilities</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>SortCapabilities</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"yes\"><name>SystemUpdateID</name><dataType>ui4</dataType></stateVariable>\
</serviceStateTable>\
</scpd>",
    )
}

async fn connection_manager_scpd() -> Response {
    xml_response(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<scpd xmlns=\"urn:schemas-upnp-org:service-1-0\">\
<specVersion><major>1</major><minor>0</minor></specVersion>\
<actionList>\
<action><name>GetProtocolInfo</name><argumentList>\
<argument><name>Source</name><direction>out</direction><relatedStateVariable>SourceProtocolInfo</relatedStateVariable></argument>\
<argument><name>Sink</name><direction>out</direction><relatedStateVariable>SinkProtocolInfo</relatedStateVariable></argument>\
</argumentList></action>\
<action><name>GetCurrentConnectionIDs</name><argumentList><argument><name>ConnectionIDs</name><direction>out</direction><relatedStateVariable>CurrentConnectionIDs</relatedStateVariable></argument></argumentList></action>\
<action><name>GetCurrentConnectionInfo</name><argumentList>\
<argument><name>ConnectionID</name><direction>in</direction><relatedStateVariable>A_ARG_TYPE_ConnectionID</relatedStateVariable></argument>\
<argument><name>RcsID</name><direction>out</direction><relatedStateVariable>A_ARG_TYPE_RcsID</relatedStateVariable></argument>\
<argument><name>AVTransportID</name><direction>out</direction><relatedStateVariable>A_ARG_TYPE_AVTransportID</relatedStateVariable></argument>\
<argument><name>ProtocolInfo</name><direction>out</direction><relatedStateVariable>A_ARG_TYPE_ProtocolInfo</relatedStateVariable></argument>\
<argument><name>PeerConnectionManager</name><direction>out</direction><relatedStateVariable>A_ARG_TYPE_ConnectionManager</relatedStateVariable></argument>\
<argument><name>PeerConnectionID</name><direction>out</direction><relatedStateVariable>A_ARG_TYPE_ConnectionID</relatedStateVariable></argument>\
<argument><name>Direction</name><direction>out</direction><relatedStateVariable>A_ARG_TYPE_Direction</relatedStateVariable></argument>\
<argument><name>Status</name><direction>out</direction><relatedStateVariable>A_ARG_TYPE_ConnectionStatus</relatedStateVariable></argument>\
</argumentList></action>\
</actionList>\
<serviceStateTable>\
<stateVariable sendEvents=\"yes\"><name>SourceProtocolInfo</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"yes\"><name>SinkProtocolInfo</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"yes\"><name>CurrentConnectionIDs</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_ConnectionStatus</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_ConnectionManager</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_Direction</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_ProtocolInfo</name><dataType>string</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_ConnectionID</name><dataType>i4</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_AVTransportID</name><dataType>i4</dataType></stateVariable>\
<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_RcsID</name><dataType>i4</dataType></stateVariable>\
</serviceStateTable>\
</scpd>",
    )
}

async fn get_protocol_info() -> Response {
    soap_response(
        "u:GetProtocolInfoResponse",
        CONNECTION_MANAGER,
        "<Source>http-get:*:video/mp4:*,http-get:*:video/x-matroska:*,http-get:*:video/mpeg:*,http-get:*:video/quicktime:*,http-get:*:audio/mpeg:*,http-get:*:audio/mp4:*,http-get:*:audio/flac:*,http-get:*:audio/x-wav:*,http-get:*:image/jpeg:*,http-get:*:image/png:*,http-get:*:text/srt:*</Source><Sink></Sink>",
    )
}

async fn browse(
    State(state): State<Arc<SharedServerState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return (StatusCode::FORBIDDEN, "Blocked.").into_response();
    }
    if !dlna_authorized(&state, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Basic realm=\"xshared\"")],
            "Password required.",
        )
            .into_response();
    }
    let object_id = xml_tag_value(&body, "ObjectID").unwrap_or_else(|| "0".to_string());
    let browse_flag = xml_tag_value(&body, "BrowseFlag")
        .unwrap_or_else(|| "BrowseDirectChildren".to_string());
    let starting_index = xml_tag_value(&body, "StartingIndex")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let requested_count = xml_tag_value(&body, "RequestedCount")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0);

    let (mounts, dlna_port, access_mode) = match state.config.read() {
        Ok(cfg) => (cfg.mounts.clone(), cfg.dlna_port, cfg.access_mode),
        Err(_) => return soap_fault(501, "Action Failed"),
    };
    if access_mode == AccessMode::DropBox {
        return (StatusCode::FORBIDDEN, "DLNA is disabled in Drop-Box mode.").into_response();
    }
    if mounts.is_empty() {
        return soap_fault(701, "No such object");
    }
    let ip = state.advertised_ip();
    let Some(rel) = object_rel(&object_id) else {
        return soap_fault(701, "No such object");
    };

    let metadata_only = browse_flag.eq_ignore_ascii_case("BrowseMetadata");
    let (entries, total) = if rel.is_empty() && mounts.len() > 1 {
        let entries: Vec<DavItem> = mounts
            .iter()
            .map(|mount| DavItem::container(mount.name.clone(), mount.name.clone(), "0"))
            .collect();
        (entries, 0usize)
    } else {
        let resolved = match resolve_virtual_path(&mounts, &rel) {
            Ok(resolved) => resolved,
            Err(_) => return soap_fault(701, "No such object"),
        };
        if metadata_only {
            let Some(entry) =
                dav_item_for(&resolved.target, &rel, &parent_id(&rel), &ip, dlna_port)
            else {
                return soap_fault(701, "No such object");
            };
            (vec![entry], 1usize)
        } else {
            if !resolved.target.exists() {
                return soap_fault(701, "No such object");
            }
            if !resolved.target.is_dir() {
                (Vec::new(), 0usize)
            } else {
                let mut items = list_children(&resolved.target, &rel, &ip, dlna_port);
                let total = items.len();
                let start = starting_index.min(total);
                let take = if requested_count == 0 {
                    total - start
                } else {
                    requested_count.min(total - start)
                }
                .min(MAX_BROWSE_RESULTS);
                items = items.into_iter().skip(start).take(take).collect();
                (items, total)
            }
        }
    };

    let mut didl = String::from(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\" \
xmlns:sec=\"http://www.sec.co.kr/dlna\">",
    );
    for entry in &entries {
        didl.push_str(&entry.xml);
    }
    didl.push_str("</DIDL-Lite>");

    let inner = format!(
        "<Result>{}</Result><NumberReturned>{}</NumberReturned><TotalMatches>{}</TotalMatches><UpdateID>0</UpdateID>",
        escape_svg_text(&didl),
        entries.len(),
        total
    );
    soap_response("u:BrowseResponse", CONTENT_DIRECTORY, &inner)
}

fn soap_response(action: &str, service: &str, inner: &str) -> Response {
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
<s:Body><{} xmlns:u=\"{}\">{}</{}></s:Body></s:Envelope>",
        action, service, inner, action
    );
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/xml; charset=utf-8")],
        xml,
    )
        .into_response()
}

fn soap_fault(code: u32, description: &str) -> Response {
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
<s:Body><s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail>\
<UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\"><errorCode>{}</errorCode><errorDescription>{}</errorDescription></UPnPError>\
</detail></s:Fault></s:Body></s:Envelope>",
        code, description
    );
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        [(header::CONTENT_TYPE, "text/xml; charset=utf-8")],
        xml,
    )
        .into_response()
}

/// Object IDs are `0` for the root and `p:<rel>` for everything else, so a
/// real folder called `0` cannot shadow the root.
fn object_rel(object_id: &str) -> Option<String> {
    let trimmed = object_id.trim();
    if trimmed == "0" {
        return Some(String::new());
    }
    Some(trimmed.strip_prefix("p:")?.trim_matches('/').to_string())
}

fn parent_id(rel: &str) -> String {
    match rel.rsplit_once('/') {
        Some((parent, _)) if !parent.is_empty() => format!("p:{}", parent),
        _ => "0".to_string(),
    }
}

fn entry_id(rel: &str) -> String {
    if rel.is_empty() {
        "0".to_string()
    } else {
        format!("p:{}", rel)
    }
}

struct DavItem {
    xml: String,
}

impl DavItem {
    fn container(id_rel: String, title: String, parent: &str) -> Self {
        let id = entry_id(&id_rel);
        Self {
            xml: format!(
                "<container id=\"{}\" parentID=\"{}\" restricted=\"1\"><dc:title>{}</dc:title>\
<upnp:class>object.container.storageFolder</upnp:class></container>",
                escape_svg_text(&id),
                escape_svg_text(parent),
                escape_svg_text(&title),
            ),
        }
    }
}

fn dav_item_for(
    target: &Path,
    rel: &str,
    parent: &str,
    ip: &str,
    dlna_port: u16,
) -> Option<DavItem> {
    let meta = std::fs::symlink_metadata(target).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    let parent = if rel.is_empty() { "-1" } else { parent };
    let name = rel
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .map(|name| name.to_string())
        .unwrap_or_else(|| {
            target
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| "xshared".to_string())
        });
    if meta.is_dir() {
        let child_count = std::fs::read_dir(target)
            .map(|dir| {
                dir.flatten()
                    .filter(|entry| {
                        let name = entry.file_name();
                        if name == ".DS_Store" {
                            return false;
                        }
                        std::fs::symlink_metadata(entry.path())
                            .map(|m| !m.file_type().is_symlink())
                            .unwrap_or(false)
                    })
                    .count()
            })
            .unwrap_or(0);
        let id = entry_id(rel);
        return Some(DavItem {
            xml: format!(
                "<container id=\"{}\" parentID=\"{}\" restricted=\"1\" childCount=\"{}\"><dc:title>{}</dc:title>\
<upnp:class>object.container.storageFolder</upnp:class></container>",
                escape_svg_text(&id),
                escape_svg_text(parent),
                child_count,
                escape_svg_text(&name),
            ),
        });
    }

    let class = media_class(target);
    let mime = mime_guess::from_path(target).first_or_octet_stream();
    let url = media_url(ip, dlna_port, rel);
    let subtitle = if class == "object.item.videoItem" {
        subtitle_marker(target, ip, dlna_port, rel)
    } else {
        String::new()
    };
    let id = entry_id(rel);
    Some(DavItem {
        xml: format!(
            "<item id=\"{}\" parentID=\"{}\" restricted=\"1\"><dc:title>{}</dc:title>\
<upnp:class>{}</upnp:class>{}<res protocolInfo=\"http-get:*:{}:{}\" size=\"{}\">{}</res>\
<upnp:lastPlaybackPosition></upnp:lastPlaybackPosition></item>",
            escape_svg_text(&id),
            escape_svg_text(parent),
            escape_svg_text(&name),
            class,
            subtitle,
            mime,
            MEDIA_CONTENT_FEATURES,
            meta.len(),
            escape_svg_text(&url),
        ),
    })
}

fn list_children(dir: &Path, rel: &str, ip: &str, dlna_port: u16) -> Vec<DavItem> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let parent = entry_id(rel);
    let mut paths: Vec<PathBuf> = read_dir
        .flatten()
        .filter(|entry| entry.file_name() != ".DS_Store")
        .filter(|entry| !is_subtitle_file(&entry.path()))
        .filter(|entry| {
            std::fs::symlink_metadata(entry.path())
                .map(|m| !m.file_type().is_symlink())
                .unwrap_or(false)
        })
        .map(|entry| entry.path())
        .collect();
    paths.sort_by(|a, b| {
        let a_dir = a.is_dir();
        let b_dir = b.is_dir();
        b_dir.cmp(&a_dir).then_with(|| {
            a.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase()
                .cmp(&b.file_name().unwrap_or_default().to_string_lossy().to_lowercase())
        })
    });
    paths
        .into_iter()
        .filter_map(|path| {
            let child_rel = match path.file_name() {
                Some(name) => {
                    let name = name.to_string_lossy().replace('\\', "/");
                    if rel.is_empty() {
                        name
                    } else {
                        format!("{}/{}", rel, name)
                    }
                }
                None => return None,
            };
            dav_item_for(&path, &child_rel, parent.as_str(), ip, dlna_port)
        })
        .collect()
}

/// `res` size must stay the file size; the timestamp is only used internally
/// for sorting, so it is passed through this dedicated helper.
fn media_url(ip: &str, port: u16, rel: &str) -> String {
    let encoded = rel
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(urlencoding::encode)
        .collect::<Vec<_>>()
        .join("/");
    format!("http://{}:{}/dlna/media/{}", ip, port, encoded)
}

fn subtitle_marker(target: &Path, ip: &str, port: u16, rel: &str) -> String {
    let Some(parent) = target.parent() else {
        return String::new();
    };
    let stem = target.file_stem().unwrap_or_default().to_string_lossy();
    for ext in ["srt", "vtt"] {
        if !parent.join(format!("{}.{}", stem, ext)).is_file() {
            continue;
        }
        let sub_rel = match rel.rsplit_once('/') {
            Some((dir, _)) => format!("{}/{}.{}", dir, stem, ext),
            None => format!("{}.{}", stem, ext),
        };
        return format!(
            "<sec:CaptionInfoEx sec:type=\"{}\">{}</sec:CaptionInfoEx>",
            ext,
            escape_svg_text(&media_url(ip, port, &sub_rel))
        );
    }
    String::new()
}

/// Subtitles are advertised through `CaptionInfoEx` on their video instead of
/// showing up as playable items.
fn is_subtitle_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("srt" | "vtt" | "ass" | "ssa")
    )
}

fn media_class(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("mp4" | "mkv" | "avi" | "mov" | "webm" | "m4v" | "mpg" | "mpeg" | "ts" | "flv"
        | "wmv" | "m2ts") => "object.item.videoItem",
        Some("mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "wma" | "opus" | "aiff") => {
            "object.item.audioItem"
        }
        Some("jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "avif" | "heic" | "tiff") => {
            "object.item.imageItem"
        }
        _ => "object.item",
    }
}

/// Reads `<Tag>value</Tag>` from a SOAP body regardless of a namespace prefix.
fn xml_tag_value(xml: &str, tag: &str) -> Option<String> {
    let needle = format!(":{}>", tag);
    let open = xml
        .find(&needle)
        .map(|index| index + needle.len())
        .or_else(|| {
            let needle = format!("<{}>", tag);
            xml.find(&needle).map(|index| index + needle.len())
        })?;
    let rest = &xml[open..];
    let end = rest.find('<')?;
    Some(rest[..end].to_string())
}

async fn media(
    State(state): State<Arc<SharedServerState>>,
    AxumPath(path): AxumPath<String>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    let ip = extract_client_ip(&headers);
    if state.is_ip_blocked(&ip) {
        return (StatusCode::FORBIDDEN, "Blocked.").into_response();
    }
    if !dlna_authorized(&state, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Basic realm=\"xshared\"")],
            "Password required.",
        )
            .into_response();
    }
    let (mounts, access_mode) = match state.config.read() {
        Ok(cfg) => (cfg.mounts.clone(), cfg.access_mode),
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Config unavailable.").into_response(),
    };
    if access_mode == AccessMode::DropBox {
        return (StatusCode::FORBIDDEN, "DLNA is disabled in Drop-Box mode.").into_response();
    }

    let resolved = match resolve_virtual_path(&mounts, &path) {
        Ok(resolved) => resolved,
        Err(_) => return (StatusCode::BAD_REQUEST, "Invalid path.").into_response(),
    };
    if !resolved.target.is_file() {
        return (StatusCode::NOT_FOUND, "File not found.").into_response();
    }
    let meta = match std::fs::symlink_metadata(&resolved.target) {
        Ok(meta) if !meta.file_type().is_symlink() => meta,
        _ => return (StatusCode::FORBIDDEN, "Symbolic links are not served.").into_response(),
    };
    let file_size = meta.len();

    let mut file = match tokio::fs::File::open(&resolved.target).await {
        Ok(file) => file,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Failed to open file.").into_response(),
    };
    let mime = mime_guess::from_path(&resolved.target).first_or_octet_stream();
    let range = parse_byte_range(&headers, file_size);

    let (status, start, len) = match range {
        ParsedByteRange::Unsatisfiable => {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [
                    (header::CONTENT_RANGE, format!("bytes */{}", file_size)),
                    (header::ACCEPT_RANGES, "bytes".to_string()),
                ],
                Body::empty(),
            )
                .into_response()
        }
        ParsedByteRange::NoRange => (StatusCode::OK, 0, file_size),
        ParsedByteRange::Valid { start, end } => (
            StatusCode::PARTIAL_CONTENT,
            start,
            end.saturating_sub(start) + 1,
        ),
    };

    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime.as_ref())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, len.to_string())
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header("transferMode.dlna.org", "Streaming")
        .header("contentFeatures.dlna.org", MEDIA_CONTENT_FEATURES)
        .header(header::CACHE_CONTROL, "no-cache");
    if let ParsedByteRange::Valid { start, end } = range {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{}", start, end, file_size),
        );
    }

    if method == Method::HEAD {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    if start > 0 && file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Seek failed.").into_response();
    }
    let client_id = state.touch_client(
        &ip,
        &extract_user_agent(&headers),
        None,
        0,
    );
    let reader = ByteCountingReader::new(
        file.take(len),
        state.clone(),
        Some(client_id),
    );
    builder
        .body(Body::from_stream(ReaderStream::new(reader)))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn dlna_authorized(state: &SharedServerState, headers: &HeaderMap) -> bool {
    if is_authenticated(state, headers) {
        return true;
    }
    let required = match state.config.read() {
        Ok(cfg) => cfg.password.clone().filter(|pw| !pw.is_empty()),
        Err(_) => return false,
    };
    let Some(expected) = required else {
        return true;
    };
    basic_auth_password(headers)
        .map(|supplied| constant_time_eq(supplied.as_bytes(), expected.as_bytes()))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_ids_round_trip() {
        assert_eq!(object_rel("0").as_deref(), Some(""));
        assert_eq!(object_rel("p:Photos/x.jpg").as_deref(), Some("Photos/x.jpg"));
        assert!(object_rel("bogus").is_none());
        assert_eq!(entry_id(""), "0");
        assert_eq!(entry_id("Photos/x.jpg"), "p:Photos/x.jpg");
        assert_eq!(parent_id("Photos/x.jpg"), "p:Photos");
        assert_eq!(parent_id("Photos"), "0");
    }

    #[test]
    fn soap_tags_parse_with_or_without_prefix() {
        let body = "<u:Browse><ObjectID>p:Music</ObjectID><StartingIndex>0</StartingIndex></u:Browse>";
        assert_eq!(xml_tag_value(body, "ObjectID").as_deref(), Some("p:Music"));
        assert_eq!(xml_tag_value(body, "StartingIndex").as_deref(), Some("0"));
        assert!(xml_tag_value(body, "Missing").is_none());
    }

    #[test]
    fn ssdp_targets_answer_exact_and_all() {
        assert_eq!(search_targets(Some("ssdp:all")).len(), 4);
        assert_eq!(search_targets(Some(DEVICE_TYPE)), vec![DEVICE_TYPE.to_string()]);
        assert!(search_targets(Some("urn:other")).is_empty());
        assert_eq!(search_targets(None).len(), 4);
    }

    #[test]
    fn media_urls_are_encoded() {
        assert_eq!(
            media_url("192.168.1.5", 8200, "Photos/a b.jpg"),
            "http://192.168.1.5:8200/dlna/media/Photos/a%20b.jpg"
        );
    }

    fn state_with_mode(access_mode: AccessMode) -> Arc<SharedServerState> {
        SharedServerState::new(crate::server::ServerConfig {
            mounts: Vec::new(),
            port: 0,
            bind_ip: Some("127.0.0.1".to_string()),
            password: None,
            access_mode,
            allow_delete: false,
            trash_enabled: false,
            upload_conflict: crate::server::UploadConflict::Rename,
            speed_limit_kbps: 0,
            dlna_enabled: true,
            dlna_port: 8200,
        })
    }

    #[tokio::test]
    async fn drop_box_disables_dlna() {
        let state = state_with_mode(AccessMode::DropBox);
        let (_tx, rx) = oneshot::channel();
        assert!(run_http_server(state.clone(), 0, rx).await.is_ok());
        assert!(spawn_ssdp(state).is_none());
    }

    #[test]
    fn subtitle_files_are_hidden_from_listings() {
        assert!(is_subtitle_file(Path::new("clip.srt")));
        assert!(is_subtitle_file(Path::new("clip.VTT")));
        assert!(!is_subtitle_file(Path::new("clip.mp4")));
    }

    #[test]
    fn media_classes_cover_common_types() {
        assert_eq!(media_class(Path::new("x.mkv")), "object.item.videoItem");
        assert_eq!(media_class(Path::new("x.flac")), "object.item.audioItem");
        assert_eq!(media_class(Path::new("x.png")), "object.item.imageItem");
        assert_eq!(media_class(Path::new("x.txt")), "object.item");
    }
}
