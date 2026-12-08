//! A hand-written DevTools client for Discord: an HTTP GET on `/json` and the WebSocket frames
//! that `Runtime.evaluate` needs (client mask, continuation, ping and close). It is a one-off
//! use on localhost, so no new dependency.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::json::Json;

/// Deadline for the `/json` GET, like the original script's `urlopen`.
const HTTP_TIMEOUT: Duration = Duration::from_secs(2);
/// Deadline for opening the WebSocket, like the script's `open_timeout`.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// Deadline for each message, like the script's `wait_for(ws.recv(), 20)`.
const RECV_TIMEOUT: Duration = Duration::from_secs(20);
/// The same message cap as the script (`max_size=2**22`).
const MAX_MESSAGE: usize = 4 << 20;
/// Size of each socket read: the rest of a frame arrives in later reads.
const CHUNK: usize = 8 * 1024;

pub const OP_CONT: u8 = 0;
pub const OP_TEXT: u8 = 1;
pub const OP_CLOSE: u8 = 8;
pub const OP_PING: u8 = 9;
pub const OP_PONG: u8 = 10;

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct DevtoolsError {
    message: String,
}

impl DevtoolsError {
    /// An error with a ready-made message; callers of the client create their own too (a JS
    /// failure, the injection deadline).
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

fn transport(e: std::io::Error) -> DevtoolsError {
    DevtoolsError::new(e.to_string())
}

/// A decoded WebSocket frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawFrame {
    pub fin: bool,
    pub opcode: u8,
    pub payload: Vec<u8>,
}

/// What could be extracted from the bytes read so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Parsed {
    /// More bytes are needed for the whole frame.
    Incomplete,
    Frame(RawFrame),
    /// Masked frame from the server: the protocol says to reject it.
    Masked,
}

/// Builds a frame; clients mask (the server does not accept unmasked frames).
pub(crate) fn encode_frame(opcode: u8, payload: &[u8], mask: Option<[u8; 4]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | opcode);
    let mask_bit = if mask.is_some() { 0x80 } else { 0 };
    match payload.len() {
        len if len < 126 => out.push(mask_bit | len as u8),
        len if len < (1 << 16) => {
            out.push(mask_bit | 126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        len => {
            out.push(mask_bit | 127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
    }
    match mask {
        Some(key) => {
            out.extend_from_slice(&key);
            for (i, byte) in payload.iter().enumerate() {
                out.push(byte ^ key[i % 4]);
            }
        }
        None => out.extend_from_slice(payload),
    }
    out
}

/// Decodes the first frame in the buffer; `Incomplete` when bytes are still missing.
pub(crate) fn parse_frame(bytes: &[u8]) -> Parsed {
    let Some((&b0, rest)) = bytes.split_first() else {
        return Parsed::Incomplete;
    };
    let Some((&b1, rest)) = rest.split_first() else {
        return Parsed::Incomplete;
    };
    if b0 & 0x70 != 0 {
        return Parsed::Masked;
    }
    let fin = b0 & 0x80 != 0;
    let opcode = b0 & 0x0f;
    let masked = b1 & 0x80 != 0;
    if masked {
        return Parsed::Masked;
    }
    let len7 = (b1 & 0x7f) as usize;
    let (length, rest) = match len7 {
        len if len < 126 => (len, rest),
        126 => {
            let Some((raw, rest)) = take::<2>(rest) else {
                return Parsed::Incomplete;
            };
            (u16::from_be_bytes(raw) as usize, rest)
        }
        _ => {
            let Some((raw, rest)) = take::<8>(rest) else {
                return Parsed::Incomplete;
            };
            (u64::from_be_bytes(raw) as usize, rest)
        }
    };
    if rest.len() < length {
        return Parsed::Incomplete;
    }
    Parsed::Frame(RawFrame {
        fin,
        opcode,
        payload: rest[..length].to_vec(),
    })
}

fn take<const N: usize>(bytes: &[u8]) -> Option<([u8; N], &[u8])> {
    let (head, rest) = bytes.split_first_chunk::<N>()?;
    Some((*head, rest))
}

/// The handshake key: 16 bytes in base64, as the protocol asks. It is derived from the clock
/// and the pid; it only needs to be valid base64, the server does not check the value.
fn handshake_key() -> String {
    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37)
        ^ (u64::from(std::process::id()) << 32);
    let mut bytes = [0u8; 16];
    for byte in &mut bytes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
    base64(&bytes)
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let bytes = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(n >> 6) as usize & 63] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[n as usize & 63] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// The WebSocket URL of the `page` target whose URL contains `needle` (the script's
/// "discord.com"). With no such target, the same error as the original script.
pub async fn page_ws_url(port: u16, needle: &str) -> Result<String, DevtoolsError> {
    let body = http_get_json(port, "/json").await?;
    let targets = body
        .as_arr()
        .ok_or_else(|| DevtoolsError::new("the DevTools target list did not arrive"))?;
    for target in targets {
        let is_page = target.get("type").and_then(Json::as_str) == Some("page");
        let url = target.get("url").and_then(Json::as_str).unwrap_or_default();
        if is_page && url.contains(needle) {
            if let Some(ws) = target.get("webSocketDebuggerUrl").and_then(Json::as_str) {
                return Ok(ws.to_owned());
            }
        }
    }
    Err(DevtoolsError::new("Discord window not found in DevTools"))
}

/// The DevTools `GET <path>` (`/json` or `/json/list`), with the original `urlopen` deadline.
pub async fn http_get_json(port: u16, path: &str) -> Result<Json, DevtoolsError> {
    let body = tokio::time::timeout(HTTP_TIMEOUT, async {
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .map_err(transport)?;
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(transport)?;
        let mut buffer = Vec::with_capacity(CHUNK);
        loop {
            let mut chunk = [0u8; CHUNK];
            let n = stream.read(&mut chunk).await.map_err(transport)?;
            if n == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..n]);
            if let Some(body) = http_body(&buffer) {
                return Ok(body);
            }
            if buffer.len() > MAX_MESSAGE {
                return Err(DevtoolsError::new(format!(
                    "DevTools {path} exceeded 4 MiB"
                )));
            }
        }
        Err(DevtoolsError::new(format!("DevTools {path} closed midway")))
    })
    .await
    .map_err(|_| DevtoolsError::new(format!("DevTools {path} did not answer within 2 s")))??;
    Json::parse(std::str::from_utf8(&body).unwrap_or_default())
        .map_err(|e| DevtoolsError::new(format!("the DevTools target list is not JSON: {e}")))
}

/// The HTTP body once the headers and the Content-Length bytes have arrived.
fn http_body(buffer: &[u8]) -> Option<Vec<u8>> {
    let text_end = buffer.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&buffer[..text_end]).ok()?;
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        return Some(b"{}".to_vec());
    }
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())?
    })?;
    let start = text_end + 4;
    let end = start.checked_add(length)?;
    buffer.get(start..end).map(|body| body.to_vec())
}

/// An open WebSocket connection to DevTools.
struct WebSocket {
    stream: TcpStream,
    buffer: Vec<u8>,
}

impl WebSocket {
    /// Opens the connection at `ws://host:port/path` and performs the handshake.
    async fn open(url: &str) -> Result<Self, DevtoolsError> {
        let (host, port, path) = split_ws_url(url)?;
        let stream = tokio::time::timeout(OPEN_TIMEOUT, async {
            let mut stream = TcpStream::connect((host.as_str(), port))
                .await
                .map_err(transport)?;
            let key = handshake_key();
            let request = format!(
                "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\n\
                 Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
            );
            stream.write_all(request.as_bytes()).await.map_err(transport)?;
            Ok(stream)
        })
        .await
        .map_err(|_| DevtoolsError::new("the DevTools WebSocket did not open within 5 s"))??;
        let mut ws = Self {
            stream,
            buffer: Vec::with_capacity(CHUNK),
        };
        let answer = ws.fill_until(handshake_answer).await?;
        if !answer.starts_with("HTTP/1.1 101") {
            return Err(DevtoolsError::new(format!(
                "DevTools refused the WebSocket: {}",
                answer.lines().next().unwrap_or_default()
            )));
        }
        Ok(ws)
    }

    async fn write_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), DevtoolsError> {
        let mask = mask_key();
        let frame = encode_frame(opcode, payload, Some(mask));
        self.stream.write_all(&frame).await.map_err(transport)
    }

    /// Reads until a whole frame is available, filling the buffer with whatever arrives.
    async fn read_frame(&mut self) -> Result<RawFrame, DevtoolsError> {
        loop {
            match parse_frame(&self.buffer) {
                Parsed::Frame(frame) => {
                    let used = frame_bytes(&self.buffer);
                    self.buffer.drain(..used);
                    return Ok(frame);
                }
                Parsed::Masked => return Err(DevtoolsError::new("masked frame from the server")),
                Parsed::Incomplete => {}
            }
            let mut chunk = [0u8; CHUNK];
            let n = self.stream.read(&mut chunk).await.map_err(transport)?;
            if n == 0 {
                return Err(DevtoolsError::new("the DevTools connection closed"));
            }
            self.buffer.extend_from_slice(&chunk[..n]);
            if self.buffer.len() > MAX_MESSAGE {
                return Err(DevtoolsError::new("DevTools frame exceeded 4 MiB"));
            }
        }
    }

    /// A whole message: answers pings, joins continuations and stops at close.
    async fn read_message(&mut self) -> Result<String, DevtoolsError> {
        tokio::time::timeout(RECV_TIMEOUT, async {
            let mut message: Vec<u8> = Vec::new();
            loop {
                let frame = self.read_frame().await?;
                match frame.opcode {
                    OP_PING => {
                        let payload = frame.payload.clone();
                        self.write_frame(OP_PONG, &payload).await?;
                    }
                    OP_PONG => {}
                    OP_CLOSE => {
                        let code = frame
                            .payload
                            .first_chunk::<2>()
                            .map(|raw| u16::from_be_bytes(*raw))
                            .unwrap_or(0);
                        let _ = self.write_frame(OP_CLOSE, &frame.payload).await;
                        return Err(DevtoolsError::new(format!(
                            "the DevTools connection closed (code {code})"
                        )));
                    }
                    OP_TEXT => {
                        message = frame.payload;
                        if frame.fin {
                            return message_text(message);
                        }
                    }
                    OP_CONT => {
                        message.extend_from_slice(&frame.payload);
                        if message.len() > MAX_MESSAGE {
                            return Err(DevtoolsError::new("DevTools message exceeded 4 MiB"));
                        }
                        if frame.fin {
                            return message_text(message);
                        }
                    }
                    other => {
                        return Err(DevtoolsError::new(format!(
                            "unexpected opcode {other} from DevTools"
                        )))
                    }
                }
            }
        })
        .await
        .map_err(|_| DevtoolsError::new("DevTools did not answer within 20 s"))?
    }

    /// Fills the buffer until the predicate succeeds; returns the accumulated header text.
    async fn fill_until(
        &mut self,
        ready: impl Fn(&[u8]) -> Option<String>,
    ) -> Result<String, DevtoolsError> {
        loop {
            if let Some(answer) = ready(&self.buffer) {
                self.buffer.clear();
                return Ok(answer);
            }
            let mut chunk = [0u8; CHUNK];
            let n = self.stream.read(&mut chunk).await.map_err(transport)?;
            if n == 0 {
                return Err(DevtoolsError::new("DevTools closed during the handshake"));
            }
            self.buffer.extend_from_slice(&chunk[..n]);
        }
    }
}

fn message_text(bytes: Vec<u8>) -> Result<String, DevtoolsError> {
    String::from_utf8(bytes).map_err(|_| DevtoolsError::new("DevTools message is not UTF-8"))
}

fn handshake_answer(buffer: &[u8]) -> Option<String> {
    let end = buffer.windows(4).position(|w| w == b"\r\n\r\n")?;
    Some(String::from_utf8_lossy(&buffer[..end]).into_owned())
}

/// How many bytes the first frame in the buffer takes up (so it can be removed after reading).
fn frame_bytes(buffer: &[u8]) -> usize {
    // parse_frame already ensured the frame is complete; only the size is recomputed.
    let len7 = (buffer[1] & 0x7f) as usize;
    let (header, length) = match len7 {
        len if len < 126 => (2, len),
        126 => {
            let mut raw = [0u8; 2];
            raw.copy_from_slice(&buffer[2..4]);
            (4, u16::from_be_bytes(raw) as usize)
        }
        _ => {
            let mut raw = [0u8; 8];
            raw.copy_from_slice(&buffer[2..10]);
            (10, u64::from_be_bytes(raw) as usize)
        }
    };
    header + length
}

fn mask_key() -> [u8; 4] {
    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0x1234)
        ^ (u64::from(std::process::id()) << 16);
    let mut key = [0u8; 4];
    for byte in &mut key {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
    key
}

fn split_ws_url(url: &str) -> Result<(String, u16, String), DevtoolsError> {
    let rest = url
        .strip_prefix("ws://")
        .ok_or_else(|| DevtoolsError::new(format!("unexpected WebSocket URL: {url}")))?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (
            host.to_owned(),
            port.parse::<u16>()
                .map_err(|_| DevtoolsError::new(format!("WebSocket URL without a port: {url}")))?,
        ),
        None => (authority.to_owned(), 80),
    };
    Ok((host, port, format!("/{path}")))
}

/// A protocol session over the WebSocket: each call carries a fresh id and waits for the
/// reply with that id (event messages in between are ignored).
pub struct Session {
    ws: WebSocket,
    next_id: u64,
}

impl Session {
    /// Opens the WebSocket (`ws://127.0.0.1:port/...`, as the target advertises it).
    pub async fn open(url: &str) -> Result<Self, DevtoolsError> {
        Ok(Self {
            ws: WebSocket::open(url).await?,
            next_id: 1,
        })
    }

    /// Calls the method and returns the reply's `result`. A protocol `error` becomes an error here.
    pub async fn call(&mut self, method: &str, params: Json) -> Result<Json, DevtoolsError> {
        let id = self.next_id;
        self.next_id += 1;
        let request = Json::obj([
            ("id", Json::num(id as i64)),
            ("method", Json::str(method)),
            ("params", params),
        ]);
        self.ws
            .write_frame(OP_TEXT, request.dump(None, false).as_bytes())
            .await?;
        let wanted = id.to_string();
        loop {
            let message = self.ws.read_message().await?;
            let parsed = Json::parse(&message)
                .map_err(|e| DevtoolsError::new(format!("the DevTools reply is not JSON: {e}")))?;
            if parsed.get("id").and_then(Json::as_num) != Some(wanted.as_str()) {
                continue;
            }
            if let Some(error) = parsed.get("error") {
                let text = error
                    .get("message")
                    .and_then(Json::as_str)
                    .unwrap_or("protocol error");
                return Err(DevtoolsError::new(text.to_owned()));
            }
            return Ok(parsed.get("result").cloned().unwrap_or(Json::Null));
        }
    }

    /// `Runtime.evaluate` with `returnByValue`; returns the whole `result` (including
    /// `exceptionDetails` if the JS failed) and leaves `awaitPromise` up to the caller.
    pub async fn evaluate(
        &mut self,
        expression: &str,
        await_promise: bool,
    ) -> Result<Json, DevtoolsError> {
        let params = Json::obj([
            ("expression", Json::str(expression)),
            ("returnByValue", Json::Bool(true)),
            ("awaitPromise", Json::Bool(await_promise)),
        ]);
        self.call("Runtime.evaluate", params).await
    }
}

/// `Runtime.evaluate` on the Discord target: the result's `value`, with `awaitPromise`, like
/// the original script.
pub async fn evaluate(port: u16, needle: &str, expression: &str) -> Result<Json, DevtoolsError> {
    let url = page_ws_url(port, needle).await?;
    let mut session = Session::open(&url).await?;
    let result = session.evaluate(expression, true).await?;
    if let Some(details) = result.get("exceptionDetails") {
        let text = details
            .get("text")
            .and_then(Json::as_str)
            .unwrap_or("JS error");
        return Err(DevtoolsError::new(text.to_owned()));
    }
    Ok(result
        .get("result")
        .and_then(|result| result.get("value"))
        .cloned()
        .unwrap_or(Json::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_frames_are_masked_with_the_key() {
        let frame = encode_frame(OP_TEXT, b"abc", Some([1, 2, 3, 4]));
        assert_eq!(&frame[..2], &[0x81, 0x80 | 3]);
        assert_eq!(&frame[2..6], &[1, 2, 3, 4]);
        assert_eq!(&frame[6..], &[b'a' ^ 1, b'b' ^ 2, b'c' ^ 3]);
    }

    #[test]
    fn frame_lengths_use_the_three_shapes() {
        let small = encode_frame(OP_TEXT, b"xy", None);
        assert_eq!(&small[..2], &[0x81, 2]);
        let mut medium = vec![0x81u8, 126, 0x01, 0x00];
        medium.extend(std::iter::repeat_n(b'a', 256));
        assert_eq!(encode_frame(OP_TEXT, &vec![b'a'; 256], None), medium);
        let mut big = vec![0x82u8, 127];
        big.extend_from_slice(&65536u64.to_be_bytes());
        big.extend(std::iter::repeat_n(7u8, 65536));
        assert_eq!(encode_frame(2, &vec![7u8; 65536], None), big);
    }

    fn parse(bytes: &[u8]) -> Parsed {
        parse_frame(bytes)
    }

    #[test]
    fn parse_reads_fin_opcode_and_the_three_lengths() {
        let Parsed::Frame(frame) = parse(&[0x81, 2, b'a', b'b']) else {
            panic!("short frame");
        };
        assert!(frame.fin);
        assert_eq!(frame.opcode, OP_TEXT);
        assert_eq!(frame.payload, b"ab");
        assert_eq!(parse(&[0x81, 2, b'a']), Parsed::Incomplete);
        let mut medium = vec![0x81, 126, 0x01, 0x00];
        medium.extend(std::iter::repeat_n(b'c', 256));
        let Parsed::Frame(frame) = parse(&medium) else {
            panic!("medium frame");
        };
        assert_eq!(frame.payload.len(), 256);
        assert_eq!(parse(&medium[..200]), Parsed::Incomplete);
    }

    #[test]
    fn continuation_frames_are_separate_frames() {
        // The first frame comes without fin (the server is the one splitting messages).
        let first = [0x01u8, 3, b'm', b'e', b'i'];
        let second = encode_frame(OP_CONT, b"o", None);
        let mut buffer = first.to_vec();
        buffer.extend_from_slice(&second);
        let Parsed::Frame(one) = parse(&buffer) else {
            panic!("first frame");
        };
        assert!(!one.fin);
        assert_eq!(one.opcode, OP_TEXT);
        // The second frame starts right after the first.
        let used = frame_bytes(&buffer);
        let Parsed::Frame(two) = parse(&buffer[used..]) else {
            panic!("second frame");
        };
        assert!(two.fin);
        assert_eq!(two.opcode, OP_CONT);
        assert_eq!(two.payload, b"o");
    }

    #[test]
    fn a_masked_server_frame_is_refused() {
        assert_eq!(parse(&[0x81, 0x80 | 1, 9, 9, 9, 9, b'x']), Parsed::Masked);
    }

    #[test]
    fn ws_urls_split_into_host_port_and_path() {
        let (host, port, path) = split_ws_url("ws://127.0.0.1:9223/devtools/page/ABC").unwrap();
        assert_eq!(
            (host.as_str(), port, path.as_str()),
            ("127.0.0.1", 9223, "/devtools/page/ABC")
        );
        assert!(split_ws_url("http://x").is_err());
    }

    #[test]
    fn the_handshake_key_is_base64_of_sixteen_bytes() {
        let key = handshake_key();
        assert_eq!(key.len(), 24, "{key}");
        assert!(key.ends_with("=="), "{key}");
        assert!(
            key.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')),
            "{key}"
        );
        assert_eq!(base64(b"disc"), "ZGlzYw==");
        assert_eq!(base64(b"dis"), "ZGlz");
        assert_eq!(base64(b"di"), "ZGk=");
    }

    #[test]
    fn http_body_waits_for_content_length() {
        let head = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n";
        assert_eq!(http_body(head), None);
        let mut whole = head.to_vec();
        whole.extend_from_slice(b"abc");
        assert_eq!(http_body(&whole), Some(b"abc".to_vec()));
        assert_eq!(
            http_body(b"HTTP/1.1 500 Boom\r\nContent-Length: 2\r\n\r\nok"),
            Some(b"{}".to_vec()),
            "an HTTP error yields an empty body, /json did not arrive"
        );
    }
}
