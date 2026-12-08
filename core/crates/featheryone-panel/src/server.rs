//! The panel server: token authorization, request rate limiting, the contract routes and the
//! per-connection loop (keep-alive, pipelining, deadlines). It knows nothing about the system:
//! state comes from the `Hub` and actions from the `Actions` interface.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket, UnixStream};
use tokio::sync::Semaphore;

use crate::actions::{ActionError, Actions, MediaAction, MicChange, WindowAction};
use crate::admin;
use crate::art::ArtCache;
use crate::http::{self, Parsed, Request, Response};
use crate::state::Hub;
use crate::token::TokenStore;

/// How long `GET /v1/state?since=` holds the response waiting for a change.
pub const LONG_POLL: Duration = Duration::from_secs(25);
/// How long the response waits for the live sources to start when the tablet has just arrived.
const READY_WAIT: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Requests per second, per token.
    pub rate_limit: u32,
    pub long_poll: Duration,
    /// Connection sitting idle between two requests.
    pub idle: Duration,
    /// A request that started arriving and never finished, or a response that will not go out.
    pub io_timeout: Duration,
    pub max_connections: usize,
    /// Accepts the local network besides loopback (see [`peer_allowed`]).
    pub lan: bool,
    /// The local socket of the phone service (Link): `/v1/link/*` is forwarded to it.
    pub link_socket: Option<PathBuf>,
    /// How long the proxy waits for the Link between two chunks (a clip export takes up to 50 s).
    pub proxy_idle: Duration,
}

impl ServerConfig {
    pub fn new(rate_limit: u32) -> Self {
        Self {
            rate_limit,
            long_poll: LONG_POLL,
            idle: Duration::from_secs(30),
            io_timeout: Duration::from_secs(10),
            max_connections: 16,
            lan: false,
            link_socket: None,
            proxy_idle: Duration::from_secs(90),
        }
    }
}

/// Token bucket per key: holds one second of requests at once and refills at the rate.
pub struct RateLimiter {
    rate: f64,
    buckets: HashMap<String, (f64, Instant)>,
}

impl RateLimiter {
    pub fn new(per_second: u32) -> Self {
        Self {
            rate: f64::from(per_second),
            buckets: HashMap::new(),
        }
    }

    pub fn allow(&mut self, key: &str, now: Instant) -> bool {
        let rate = self.rate;
        let (tokens, last) = self.buckets.entry(key.to_owned()).or_insert((rate, now));
        let refilled = *tokens + now.saturating_duration_since(*last).as_secs_f64() * rate;
        *tokens = refilled.min(rate);
        *last = now;
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

pub struct Context {
    pub hub: Arc<Hub>,
    pub tokens: Arc<Mutex<TokenStore>>,
    pub actions: Arc<dyn Actions>,
    pub config: ServerConfig,
    limiter: Mutex<RateLimiter>,
    art: ArtCache,
}

impl Context {
    pub fn new(
        hub: Arc<Hub>,
        tokens: Arc<Mutex<TokenStore>>,
        actions: Arc<dyn Actions>,
        config: ServerConfig,
    ) -> Arc<Self> {
        let limiter = Mutex::new(RateLimiter::new(config.rate_limit));
        Arc::new(Self {
            hub,
            tokens,
            actions,
            config,
            limiter,
            art: ArtCache::default(),
        })
    }
}

/// Listens on loopback only or, with `lan`, on all IPv4 interfaces: the local network address
/// changes with DHCP, so who may talk is decided by [`peer_allowed`] on each connection.
pub async fn bind(port: u16, lan: bool) -> io::Result<TcpListener> {
    let ip = if lan {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    TcpListener::bind((ip, port)).await
}

/// Who may open a connection: the PC itself always; with `lan`, also local-network addresses
/// (private and link-local). The internet and VPN overlays (CGNAT range, 100.64/10) are excluded.
pub fn peer_allowed(ip: IpAddr, lan: bool) -> bool {
    let ip = match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => return v6.is_loopback(),
        },
        v4 => v4,
    };
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || (lan && (v4.is_private() || v4.is_link_local())),
        IpAddr::V6(_) => false,
    }
}

/// Accepts connections until the listener fails. Above the limit, a new connection gets a 503 and
/// is closed.
pub async fn serve(listener: TcpListener, ctx: Arc<Context>) -> io::Error {
    let slots = Arc::new(Semaphore::new(ctx.config.max_connections));
    loop {
        let mut stream = match listener.accept().await {
            Ok((stream, peer)) if peer_allowed(peer.ip(), ctx.config.lan) => stream,
            // Outside the local network: close without answering anything.
            Ok(_) => continue,
            Err(e) => return e,
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            let busy = Response::error(503, "busy", "Too many open connections.").to_bytes(false);
            let _ = tokio::time::timeout(ctx.config.io_timeout, stream.write_all(&busy)).await;
            continue;
        };
        let ctx = ctx.clone();
        tokio::spawn(async move {
            serve_connection(stream, &ctx).await;
            drop(permit);
        });
    }
}

/// Serves a connection until it closes, asks for `close`, errors out or goes idle.
pub async fn serve_connection<S: AsyncRead + AsyncWrite + Unpin>(mut stream: S, ctx: &Context) {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match http::parse(&buf) {
            Parsed::Complete { request, consumed } => {
                buf.drain(..consumed);
                if request.path.starts_with(LINK_PREFIX) {
                    match authorize(ctx, &request) {
                        Ok(()) => proxy(&mut stream, &request, ctx).await,
                        Err(response) => {
                            write(&mut stream, &response, false, ctx).await;
                        }
                    }
                    // The Link answers with Connection: close; the tablet connection closes with
                    // it.
                    return;
                }
                let response = handle(ctx, &request).await;
                if !write(&mut stream, &response, request.keep_alive, ctx).await
                    || !request.keep_alive
                {
                    return;
                }
                continue;
            }
            Parsed::Invalid(e) => {
                let response = Response::error(e.status, e.code, e.message);
                write(&mut stream, &response, false, ctx).await;
                return;
            }
            Parsed::Incomplete => {}
        }
        let wait = if buf.is_empty() {
            ctx.config.idle
        } else {
            ctx.config.io_timeout
        };
        match tokio::time::timeout(wait, stream.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) => return,
            Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => {
                if !buf.is_empty() {
                    let response =
                        Response::error(408, "timeout", "The request did not finish in time.");
                    write(&mut stream, &response, false, ctx).await;
                }
                return;
            }
        }
    }
}

async fn write<S: AsyncWrite + Unpin>(
    stream: &mut S,
    response: &Response,
    keep_alive: bool,
    ctx: &Context,
) -> bool {
    let bytes = response.to_bytes(keep_alive);
    let sent = async {
        stream.write_all(&bytes).await?;
        stream.flush().await
    };
    matches!(
        tokio::time::timeout(ctx.config.io_timeout, sent).await,
        Ok(Ok(()))
    )
}

fn unauthorized() -> Response {
    Response::raw_json(401, br#"{"error":"unauthorized"}"#.to_vec())
        .with_header("WWW-Authenticate", "Bearer")
}

fn bad_request(message: &str) -> Response {
    Response::error(400, "bad-request", message)
}

fn ok() -> Response {
    Response::raw_json(200, br#"{"ok":true}"#.to_vec())
}

fn bearer(request: &Request) -> Option<&str> {
    let value = request.header("authorization")?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
        .filter(|t| !t.is_empty())
}

/// Valid token and within the per-second request limit.
fn authorize(ctx: &Context, request: &Request) -> Result<(), Response> {
    let serial = {
        let tokens = ctx.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        bearer(request).and_then(|t| tokens.verify(t).map(str::to_owned))
    };
    let Some(serial) = serial else {
        return Err(unauthorized());
    };
    let allowed = ctx
        .limiter
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .allow(&serial, Instant::now());
    if !allowed {
        return Err(
            Response::error(429, "rate-limited", "Too many requests per second.")
                .with_header("Retry-After", "1"),
        );
    }
    Ok(())
}

/// One whole request, from authorization to response.
pub async fn handle(ctx: &Context, request: &Request) -> Response {
    if let Err(response) = authorize(ctx, request) {
        return response;
    }
    route(ctx, request).await
}

/// Everything under this goes to the Link (clips, files, system, theme, power).
pub const LINK_PREFIX: &str = "/v1/link/";
/// Tablet headers the Link uses (resumed download, caching, JSON body).
const FORWARDED: [&str; 4] = ["range", "if-none-match", "if-range", "content-type"];

/// The request as it goes to the Link: `/v1/link/clips?x` becomes `/v1/clips?x`, without the
/// panel token (the local socket is already the authorization) and asking to close at the end.
pub fn link_request(request: &Request) -> Option<Vec<u8>> {
    let rest = request.raw_target.strip_prefix("/v1/link")?;
    // The decoded path must not climb out of its directory or contain control bytes.
    if request.path.split('/').any(|s| s == "..") || request.path.bytes().any(|b| b < 0x20) {
        return None;
    }
    let mut head = format!(
        "{} /v1{rest} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n",
        request.method
    );
    for name in FORWARDED {
        if let Some(value) = request.header(name) {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    if !request.body.is_empty() || matches!(request.method.as_str(), "POST" | "PUT") {
        head.push_str(&format!("Content-Length: {}\r\n", request.body.len()));
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(&request.body);
    Some(bytes)
}

/// Forwards the request to the Link and its response, byte by byte, to the tablet (video and images
/// included).
async fn proxy<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    request: &Request,
    ctx: &Context,
) {
    let unavailable = |message: &str| Response::error(503, "link-unavailable", message);
    let Some(socket) = &ctx.config.link_socket else {
        write(
            stream,
            &unavailable("The phone service is not connected to this panel."),
            false,
            ctx,
        )
        .await;
        return;
    };
    let Some(bytes) = link_request(request) else {
        write(stream, &bad_request("Invalid path."), false, ctx).await;
        return;
    };
    let connect = tokio::time::timeout(ctx.config.io_timeout, UnixStream::connect(socket)).await;
    let Ok(Ok(mut link)) = connect else {
        write(
            stream,
            &unavailable("The phone service did not respond."),
            false,
            ctx,
        )
        .await;
        return;
    };
    if !matches!(
        tokio::time::timeout(ctx.config.io_timeout, link.write_all(&bytes)).await,
        Ok(Ok(()))
    ) {
        write(
            stream,
            &unavailable("The phone service did not accept the request."),
            false,
            ctx,
        )
        .await;
        return;
    }
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = match tokio::time::timeout(ctx.config.proxy_idle, link.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return,
            Ok(Ok(n)) => n,
        };
        let sent = tokio::time::timeout(ctx.config.io_timeout, stream.write_all(&chunk[..n])).await;
        if !matches!(sent, Ok(Ok(()))) {
            return;
        }
    }
}

/// The discovery probe the tablet broadcasts when it cannot find the PC.
pub const DISCOVERY_PROBE: &[u8] = b"FEATHERY-PANEL?";

/// Answers discovery on the local network with the panel port (nothing more: the token is still
/// required on every request).
pub async fn answer_discovery(socket: UdpSocket, port: u16) -> io::Error {
    let reply = format!(r#"{{"service":"featheryone-panel","port":{port}}}"#);
    let mut buf = [0u8; 64];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((n, peer)) if &buf[..n] == DISCOVERY_PROBE && peer_allowed(peer.ip(), true) => {
                let _ = socket.send_to(reply.as_bytes(), peer).await;
            }
            Ok(_) => {}
            Err(e) => return e,
        }
    }
}

const ROUTES: [(&str, &str); 10] = [
    ("GET", "/v1/state"),
    ("POST", "/v1/media"),
    ("POST", "/v1/mic"),
    ("POST", "/v1/soundboard/play"),
    ("POST", "/v1/soundboard/stop"),
    ("POST", "/v1/replay/save"),
    ("POST", "/v1/volume"),
    ("GET", "/v1/media/art"),
    ("GET", "/v1/admin"),
    ("POST", "/v1/admin/run"),
];

async fn route(ctx: &Context, request: &Request) -> Response {
    let Some((method, _)) = ROUTES.iter().find(|(_, path)| *path == request.path) else {
        return Response::error(404, "not-found", "That route does not exist.");
    };
    if *method != request.method {
        return Response::error(
            405,
            "method-not-allowed",
            "Method not allowed on this route.",
        )
        .with_header("Allow", *method);
    }
    match request.path.as_str() {
        "/v1/state" => state(ctx, request).await,
        "/v1/media" => media(ctx, request).await,
        "/v1/mic" => mic(ctx, request).await,
        "/v1/soundboard/play" => soundboard_play(ctx, request).await,
        "/v1/soundboard/stop" => soundboard_stop(ctx, request).await,
        "/v1/replay/save" => replay_save(ctx, request).await,
        "/v1/media/art" => art(ctx).await,
        "/v1/admin" => admin_list(ctx).await,
        "/v1/admin/run" => admin_run(ctx, request).await,
        _ => volume(ctx, request).await,
    }
}

fn finish(result: Result<(), ActionError>) -> Response {
    match result {
        Ok(()) => ok(),
        Err(e) => Response::error(e.status, &e.code, &e.message),
    }
}

async fn state(ctx: &Context, request: &Request) -> Response {
    let since = match request.query_value("since") {
        None => None,
        Some(text) => match text.parse::<u64>() {
            Ok(version) => Some(version),
            Err(_) => return bad_request("since must be the numeric state version."),
        },
    };
    // The mark lasts until the response goes out: while the tablet waits, the sources stay on.
    let _watching = ctx.hub.watching();
    ctx.hub.wait_ready(READY_WAIT).await;
    if let Some(since) = since {
        if ctx.hub.version() == since {
            let now = ctx.hub.wait_change(since, ctx.config.long_poll).await;
            if now == since {
                return Response::empty(304);
            }
        }
    }
    Response::raw_json(200, ctx.hub.snapshot().1)
}

/// The body as a JSON object; an empty body counts as `{}` on routes that take no fields.
fn object(request: &Request, empty_ok: bool) -> Result<serde_json::Map<String, Value>, Response> {
    if request.body.iter().all(u8::is_ascii_whitespace) {
        return if empty_ok {
            Ok(serde_json::Map::new())
        } else {
            Err(bad_request("The body must be a JSON object."))
        };
    }
    match serde_json::from_slice::<Value>(&request.body) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(bad_request("The body must be a JSON object.")),
    }
}

async fn media(ctx: &Context, request: &Request) -> Response {
    let body = match object(request, false) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(action) = body
        .get("action")
        .and_then(Value::as_str)
        .and_then(MediaAction::parse)
    else {
        return bad_request("action must be play-pause, next or previous.");
    };
    finish(ctx.actions.media(action).await)
}

async fn mic(ctx: &Context, request: &Request) -> Response {
    let body = match object(request, false) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let change = match (body.get("muted"), body.get("toggle")) {
        (Some(Value::Bool(muted)), _) => MicChange::Muted(*muted),
        (None, Some(Value::Bool(true))) => MicChange::Toggle,
        _ => return bad_request("Use {\"muted\": true|false} or {\"toggle\": true}."),
    };
    finish(ctx.actions.mic(change).await)
}

async fn soundboard_play(ctx: &Context, request: &Request) -> Response {
    let body = match object(request, false) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(slot) = body.get("slot").and_then(Value::as_str) else {
        return bad_request("Missing slot (string).");
    };
    // Only a slot the state lists reaches pwsp-cli: free text never becomes an argument.
    let known = ctx
        .hub
        .read(|state| state.soundboard.iter().any(|s| s.slot == slot));
    if !known {
        return Response::error(404, "unknown-slot", "That slot is not on the soundboard.");
    }
    finish(ctx.actions.soundboard_play(slot).await)
}

async fn soundboard_stop(ctx: &Context, request: &Request) -> Response {
    if let Err(response) = object(request, true) {
        return response;
    }
    finish(ctx.actions.soundboard_stop().await)
}

async fn replay_save(ctx: &Context, request: &Request) -> Response {
    if let Err(response) = object(request, true) {
        return response;
    }
    let active = ctx.hub.read(|state| state.replay.is_some_and(|r| r.active));
    if !active {
        return Response::error(
            409,
            "replay-off",
            "The replay only records while a game is open.",
        );
    }
    finish(ctx.actions.replay_save().await)
}

/// The cover art of the current track (the key in the query only keeps the tablet from reusing the
/// old one).
async fn art(ctx: &Context) -> Response {
    let Some(url) = ctx
        .hub
        .read(|s| s.media.as_ref().and_then(|m| m.art_url.clone()))
    else {
        return Response::error(404, "no-art", "The track has no cover art.");
    };
    match ctx.art.get(&url).await {
        Ok(art) => Response::bytes(200, art.content_type, art.bytes.to_vec()),
        Err(e) => Response::error(404, "no-art", &e),
    }
}

async fn admin_list(ctx: &Context) -> Response {
    let windows = ctx.actions.windows().await;
    Response::json(
        200,
        &serde_json::json!({"actions": admin::CATALOG, "windows": windows}),
    )
}

async fn admin_run(ctx: &Context, request: &Request) -> Response {
    let body = match object(request, false) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(id) = body.get("id").and_then(Value::as_str) else {
        return bad_request("Missing action id.");
    };
    let window = match id {
        "window-close" => Some(WindowAction::Close),
        "window-kill" => Some(WindowAction::Kill),
        _ => None,
    };
    if let Some(action) = window {
        let Some(address) = body
            .get("address")
            .and_then(Value::as_str)
            .filter(|a| admin::valid_address(a))
        else {
            return bad_request("Missing window address (0x...).");
        };
        return finish(ctx.actions.window(address, action).await);
    }
    let Some(action) = admin::find(id) else {
        return Response::error(404, "unknown-action", "That action does not exist.");
    };
    finish(ctx.actions.admin(action).await)
}

const MAX_VOLUME: u64 = 150;
const MAX_ID: usize = 256;

async fn volume(ctx: &Context, request: &Request) -> Response {
    let body = match object(request, false) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(id) = body
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.len() <= MAX_ID)
    else {
        return bad_request("Missing app id (string).");
    };
    let Some(volume) = body
        .get("volume")
        .and_then(Value::as_u64)
        .filter(|v| *v <= MAX_VOLUME)
    else {
        return bad_request("volume must be an integer from 0 to 150.");
    };
    let muted = match body.get("muted") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(muted)) => Some(*muted),
        Some(_) => return bad_request("muted must be true or false."),
    };
    finish(ctx.actions.volume(id, volume as u32, muted).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_allows_a_burst_then_refills_with_time() {
        let mut limiter = RateLimiter::new(30);
        let start = Instant::now();
        for i in 0..30 {
            assert!(limiter.allow("a", start), "request {i} fits in the second");
        }
        assert!(
            !limiter.allow("a", start),
            "the 31st at the same instant is rejected"
        );
        assert!(
            limiter.allow("b", start),
            "another token has its own bucket"
        );
        // 100 ms refill 3 tokens.
        let later = start + Duration::from_millis(100);
        for _ in 0..3 {
            assert!(limiter.allow("a", later));
        }
        assert!(!limiter.allow("a", later));
    }

    #[test]
    fn rate_limiter_never_stores_more_than_one_second_of_credit() {
        let mut limiter = RateLimiter::new(5);
        let start = Instant::now();
        assert!(limiter.allow("a", start));
        let much_later = start + Duration::from_secs(3600);
        for _ in 0..5 {
            assert!(limiter.allow("a", much_later));
        }
        assert!(!limiter.allow("a", much_later));
    }

    #[test]
    fn bearer_accepts_the_scheme_in_any_case_and_refuses_the_rest() {
        let with = |value: &str| Request {
            method: "GET".into(),
            path: "/".into(),
            query: vec![],
            raw_target: "/".into(),
            headers: vec![("authorization".into(), value.into())],
            body: vec![],
            keep_alive: true,
        };
        assert_eq!(bearer(&with("Bearer abc")), Some("abc"));
        assert_eq!(bearer(&with("bearer abc")), Some("abc"));
        assert_eq!(bearer(&with("Basic abc")), None);
        assert_eq!(bearer(&with("Bearer ")), None);
        assert_eq!(bearer(&with("Bearer")), None);
    }
}

#[cfg(test)]
mod peer_tests {
    use super::peer_allowed;
    use std::net::IpAddr;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn the_panel_only_talks_to_the_pc_and_the_local_network() {
        for local in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert!(peer_allowed(ip(local), false), "{local}");
            assert!(peer_allowed(ip(local), true), "{local}");
        }
        for lan in [
            "172.16.5.20",
            "10.0.0.5",
            "172.20.1.2",
            "169.254.3.4",
            "::ffff:10.1.2.3",
        ] {
            assert!(!peer_allowed(ip(lan), false), "{lan} without lan");
            assert!(peer_allowed(ip(lan), true), "{lan} with lan");
        }
        for outside in [
            "8.8.8.8",
            "203.0.113.9",
            "198.51.100.7",
            "fe80::1",
            "2001:db8::1",
        ] {
            assert!(!peer_allowed(ip(outside), true), "{outside}");
        }
    }
}
