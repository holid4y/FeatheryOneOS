//! Hand-written HTTP/1.1, only what the panel needs: requests with `Content-Length` (no chunked),
//! keep-alive, pipelining (the consumed count says where the next request starts) and size limits.

use serde::Serialize;

/// Headers and request line, together.
pub const MAX_HEAD: usize = 16 * 1024;
/// Request body: the largest panel JSON is a few dozen bytes.
pub const MAX_BODY: usize = 64 * 1024;
const MAX_TARGET: usize = 2048;
const MAX_HEADERS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    /// The target as it arrived (path and query, undecoded), for forwarding to the Link.
    pub raw_target: String,
    /// Lowercase names.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub keep_alive: bool,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn query_value(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// A request that cannot be served, with the status and error body it deserves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpError {
    pub status: u16,
    pub code: &'static str,
    pub message: &'static str,
}

const fn err(status: u16, code: &'static str, message: &'static str) -> HttpError {
    HttpError {
        status,
        code,
        message,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    /// More bytes are needed (headers or body).
    Incomplete,
    /// A whole request and how many buffer bytes it took.
    Complete {
        request: Request,
        consumed: usize,
    },
    Invalid(HttpError),
}

/// Reads the first request from the buffer. The limits apply before the body arrives: a body
/// that is too large is refused from the header, without waiting for or storing the bytes.
pub fn parse(buf: &[u8]) -> Parsed {
    let Some(head_end) = find(buf, b"\r\n\r\n") else {
        if buf.len() > MAX_HEAD {
            return Parsed::Invalid(err(431, "header-too-large", "Headers too large."));
        }
        return Parsed::Incomplete;
    };
    if head_end > MAX_HEAD {
        return Parsed::Invalid(err(431, "header-too-large", "Headers too large."));
    }
    let Ok(head) = std::str::from_utf8(&buf[..head_end]) else {
        return Parsed::Invalid(err(400, "bad-request", "Headers are not valid UTF-8."));
    };
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let (method, target, version) = match split_request_line(request_line) {
        Ok(parts) => parts,
        Err(e) => return Parsed::Invalid(e),
    };
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        if headers.len() >= MAX_HEADERS {
            return Parsed::Invalid(err(431, "header-too-large", "Too many headers."));
        }
        let Some((name, value)) = line.split_once(':') else {
            return Parsed::Invalid(err(400, "bad-request", "Malformed header."));
        };
        if name.is_empty() || !name.bytes().all(is_token_byte) {
            return Parsed::Invalid(err(400, "bad-request", "Invalid header name."));
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    if values(&headers, "transfer-encoding").next().is_some() {
        return Parsed::Invalid(err(
            501,
            "unsupported",
            "Transfer-Encoding is not supported; use Content-Length.",
        ));
    }
    let mut length = None;
    for value in values(&headers, "content-length") {
        let Some(parsed) = parse_length(value) else {
            return Parsed::Invalid(err(400, "bad-request", "Invalid Content-Length."));
        };
        if length.is_some_and(|previous| previous != parsed) {
            return Parsed::Invalid(err(400, "bad-request", "Conflicting Content-Length."));
        }
        length = Some(parsed);
    }
    let length = length.unwrap_or(0);
    if length > MAX_BODY {
        return Parsed::Invalid(err(413, "body-too-large", "Body too large."));
    }
    let body_start = head_end + 4;
    if buf.len() < body_start + length {
        return Parsed::Incomplete;
    }
    let connection = values(&headers, "connection")
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().to_ascii_lowercase())
        .collect::<Vec<_>>();
    let keep_alive = if version == "HTTP/1.1" {
        !connection.iter().any(|t| t == "close")
    } else {
        connection.iter().any(|t| t == "keep-alive")
    };
    let (path, query) = split_target(target);
    let Some(path) = percent_decode(path) else {
        return Parsed::Invalid(err(400, "bad-request", "Path has an invalid escape."));
    };
    let Some(query) = parse_query(query) else {
        return Parsed::Invalid(err(400, "bad-request", "Query has an invalid escape."));
    };
    Parsed::Complete {
        request: Request {
            method: method.to_owned(),
            path,
            query,
            raw_target: target.to_owned(),
            headers,
            body: buf[body_start..body_start + length].to_vec(),
            keep_alive,
        },
        consumed: body_start + length,
    }
}

/// The values of a header (name already lowercase), one per occurrence.
fn values<'a>(headers: &'a [(String, String)], name: &'a str) -> impl Iterator<Item = &'a str> {
    headers
        .iter()
        .filter(move |(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn split_request_line(line: &str) -> Result<(&str, &str, &str), HttpError> {
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(err(400, "bad-request", "Malformed request line."));
    };
    if method.is_empty() || method.len() > 16 || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(err(400, "bad-request", "Invalid method."));
    }
    if target.len() > MAX_TARGET {
        return Err(err(414, "uri-too-long", "Address too large."));
    }
    if !target.starts_with('/') {
        return Err(err(400, "bad-request", "The address must start with /."));
    }
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(err(505, "http-version", "Only HTTP/1.1 and HTTP/1.0."));
    }
    Ok((method, target, version))
}

fn parse_length(value: &str) -> Option<usize> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // A number that does not fit in usize exceeds any limit: it becomes "too large".
    Some(value.parse().unwrap_or(usize::MAX))
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn split_target(target: &str) -> (&str, &str) {
    target.split_once('?').unwrap_or((target, ""))
}

fn parse_query(query: &str) -> Option<Vec<(String, String)>> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((percent_decode(name)?, percent_decode(value)?))
        })
        .collect()
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// The response: JSON and, sometimes, extra headers (`Retry-After`, `Allow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    pub extra: Vec<(&'static str, String)>,
    pub content_type: &'static str,
}

const JSON: &str = "application/json; charset=utf-8";

impl Response {
    pub fn json<T: Serialize>(status: u16, value: &T) -> Self {
        Self {
            status,
            // Serializing these types cannot fail (only text and numbers); an empty body
            // would be the worst case, never a panic.
            body: serde_json::to_vec(value).unwrap_or_default(),
            extra: Vec::new(),
            content_type: JSON,
        }
    }

    pub fn raw_json(status: u16, body: Vec<u8>) -> Self {
        Self {
            status,
            body,
            extra: Vec::new(),
            content_type: JSON,
        }
    }

    /// Binary body (the track's cover art).
    pub fn bytes(status: u16, content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status,
            body,
            extra: Vec::new(),
            content_type,
        }
    }

    /// No body (the 304).
    pub fn empty(status: u16) -> Self {
        Self {
            status,
            body: Vec::new(),
            extra: Vec::new(),
            content_type: JSON,
        }
    }

    /// `{"error": code, "message": text}`, the contract's error format.
    pub fn error(status: u16, code: &str, message: &str) -> Self {
        Self::json(
            status,
            &serde_json::json!({"error": code, "message": message}),
        )
    }

    pub fn with_header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.extra.push((name, value.into()));
        self
    }

    pub fn to_bytes(&self, keep_alive: bool) -> Vec<u8> {
        let mut head = format!("HTTP/1.1 {} {}\r\n", self.status, reason(self.status));
        if self.status != 304 {
            head.push_str(&format!("Content-Type: {}\r\n", self.content_type));
            head.push_str(&format!("Content-Length: {}\r\n", self.body.len()));
        }
        head.push_str("Cache-Control: no-store\r\n");
        head.push_str(if keep_alive {
            "Connection: keep-alive\r\n"
        } else {
            "Connection: close\r\n"
        });
        for (name, value) in &self.extra {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        414 => "URI Too Long",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        505 => "HTTP Version Not Supported",
        _ => "Status",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete(bytes: &[u8]) -> (Request, usize) {
        match parse(bytes) {
            Parsed::Complete { request, consumed } => (request, consumed),
            other => panic!("expected a complete request, got {other:?}"),
        }
    }

    fn invalid(bytes: &[u8]) -> HttpError {
        match parse(bytes) {
            Parsed::Invalid(e) => e,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    #[test]
    fn simple_get_with_query_and_headers() {
        let (r, n) = complete(
            b"GET /v1/state?since=42&x=a%20b HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer abc\r\n\r\n",
        );
        assert_eq!(r.method, "GET");
        assert_eq!(r.path, "/v1/state");
        assert_eq!(r.query_value("since"), Some("42"));
        assert_eq!(r.query_value("x"), Some("a b"));
        assert_eq!(r.header("authorization"), Some("Bearer abc"));
        assert!(r.keep_alive);
        assert!(r.body.is_empty());
        assert_eq!(
            n,
            b"GET /v1/state?since=42&x=a%20b HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer abc\r\n\r\n".len()
        );
    }

    #[test]
    fn pipelined_requests_are_consumed_one_at_a_time() {
        let first = b"POST /v1/mic HTTP/1.1\r\nContent-Length: 15\r\n\r\n{\"toggle\":true}";
        let second = b"GET /v1/state HTTP/1.1\r\n\r\n";
        let mut both = first.to_vec();
        both.extend_from_slice(second);
        let (r1, n1) = complete(&both);
        assert_eq!(n1, first.len());
        assert_eq!(r1.body, b"{\"toggle\":true}");
        let (r2, n2) = complete(&both[n1..]);
        assert_eq!(n2, second.len());
        assert_eq!(r2.path, "/v1/state");
    }

    #[test]
    fn incomplete_head_and_body_wait_for_more_bytes() {
        assert_eq!(parse(b"GET /v1/state HTT"), Parsed::Incomplete);
        assert_eq!(parse(b""), Parsed::Incomplete);
        assert_eq!(
            parse(b"POST /v1/mic HTTP/1.1\r\nContent-Length: 10\r\n\r\n{\"a"),
            Parsed::Incomplete
        );
    }

    #[test]
    fn oversized_head_without_terminator_is_refused_at_the_limit() {
        let mut big = b"GET / HTTP/1.1\r\nX: ".to_vec();
        big.extend(std::iter::repeat_n(b'a', MAX_HEAD + 1));
        assert_eq!(invalid(&big).status, 431);
        let mut with_end = big.clone();
        with_end.extend_from_slice(b"\r\n\r\n");
        assert_eq!(invalid(&with_end).status, 431);
    }

    #[test]
    fn oversized_body_is_refused_from_the_header_alone() {
        let head = format!(
            "POST /v1/mic HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY + 1
        );
        assert_eq!(invalid(head.as_bytes()).status, 413);
        let huge = b"POST /v1/mic HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\n";
        assert_eq!(invalid(huge).status, 413);
    }

    #[test]
    fn body_exactly_at_the_limit_is_accepted() {
        let mut bytes =
            format!("POST /x HTTP/1.1\r\nContent-Length: {MAX_BODY}\r\n\r\n").into_bytes();
        bytes.extend(std::iter::repeat_n(b'x', MAX_BODY));
        let (r, n) = complete(&bytes);
        assert_eq!(r.body.len(), MAX_BODY);
        assert_eq!(n, bytes.len());
    }

    #[test]
    fn malformed_requests_are_400() {
        for bytes in [
            &b"GET\r\n\r\n"[..],
            b"GET / HTTP/1.1 extra\r\n\r\n",
            b"get / HTTP/1.1\r\n\r\n",
            b"GET v1/state HTTP/1.1\r\n\r\n",
            b"GET / HTTP/1.1\r\nno-colon\r\n\r\n",
            b"GET / HTTP/1.1\r\n: empty\r\n\r\n",
            b"GET / HTTP/1.1\r\nBad Name: x\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: abc\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nxx",
            b"GET /%zz HTTP/1.1\r\n\r\n",
            b"GET /?a=%f HTTP/1.1\r\n\r\n",
            b"GET /\xff HTTP/1.1\r\n\r\n",
        ] {
            assert_eq!(
                invalid(bytes).status,
                400,
                "{:?}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    #[test]
    fn long_target_version_and_chunked_have_their_own_statuses() {
        let long = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(MAX_TARGET));
        assert_eq!(invalid(long.as_bytes()).status, 414);
        assert_eq!(invalid(b"GET / HTTP/2.0\r\n\r\n").status, 505);
        assert_eq!(
            invalid(b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n").status,
            501
        );
    }

    #[test]
    fn too_many_headers_are_refused() {
        let mut text = String::from("GET / HTTP/1.1\r\n");
        for i in 0..=MAX_HEADERS {
            text.push_str(&format!("X-{i}: v\r\n"));
        }
        text.push_str("\r\n");
        assert_eq!(invalid(text.as_bytes()).status, 431);
    }

    #[test]
    fn keep_alive_follows_version_and_connection_header() {
        assert!(complete(b"GET / HTTP/1.1\r\n\r\n").0.keep_alive);
        assert!(
            !complete(b"GET / HTTP/1.1\r\nConnection: close\r\n\r\n")
                .0
                .keep_alive
        );
        assert!(!complete(b"GET / HTTP/1.0\r\n\r\n").0.keep_alive);
        assert!(
            complete(b"GET / HTTP/1.0\r\nConnection: Keep-Alive\r\n\r\n")
                .0
                .keep_alive
        );
    }

    #[test]
    fn response_bytes_carry_length_type_and_connection() {
        let text =
            String::from_utf8(Response::error(404, "not-found", "Does not exist.").to_bytes(true))
                .unwrap();
        assert!(text.starts_with("HTTP/1.1 404 Not Found\r\n"));
        assert!(text.contains("Content-Type: application/json; charset=utf-8\r\n"));
        assert!(text.contains("Connection: keep-alive\r\n"));
        let body = text.split("\r\n\r\n").nth(1).unwrap();
        assert!(text.contains(&format!("Content-Length: {}\r\n", body.len())));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(body).unwrap(),
            serde_json::json!({"error": "not-found", "message": "Does not exist."})
        );
    }

    #[test]
    fn a_304_has_no_body_headers_and_extra_headers_are_written() {
        let text = String::from_utf8(
            Response::empty(304)
                .with_header("Retry-After", "1")
                .to_bytes(false),
        )
        .unwrap();
        assert!(text.starts_with("HTTP/1.1 304 Not Modified\r\n"));
        assert!(!text.contains("Content-Length"));
        assert!(text.contains("Connection: close\r\n"));
        assert!(text.contains("Retry-After: 1\r\n"));
        assert!(text.ends_with("\r\n\r\n"));
    }
}
