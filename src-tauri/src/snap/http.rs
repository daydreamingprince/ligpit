//! HTTP parsing and response writing for the Phone Snap local server.

use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
pub const MAX_HEADER_BYTES: usize = 8 * 1024;
/// One 256 KiB piece as hex (524,320 bytes) plus its JSON envelope.
pub const MAX_PIECE_BODY_BYTES: usize = 600 * 1024;
pub const MAX_HELLO_BODY_BYTES: usize = 4 * 1024;
pub const MAX_DONE_BODY_BYTES: usize = 1024;

// The page the phone opens. Its look is in src/features/snap/phone; the two scripts that talk to
// this computer are in page/, apart from the app's own front end, which makes no requests.
const PHONE_HTML: &str = include_str!("../../../src/features/snap/phone/index.html");
pub const PHONE_CSS: &str = include_str!("../../../src/features/snap/phone/phone.css");
pub const PHONE_JS: &str = concat!(
    include_str!("page/seal.js"),
    include_str!("page/send.js"),
    include_str!("../../../src/features/snap/phone/phone.js"),
);

/// The page with its two files under the names the server answers to.
pub fn phone_html() -> String {
    PHONE_HTML
        .replace("href=\"phone.css\"", "href=\"/app.css\"")
        .replace("src=\"phone.js\"", "src=\"/app.js\"")
}

#[derive(Debug, Clone, Copy)]
pub struct ServerConfig {
    pub header_timeout: Duration,
    pub body_timeout: Duration,
    pub write_timeout: Duration,
    pub max_connections: usize,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            header_timeout: Duration::from_secs(5),
            body_timeout: Duration::from_secs(10),
            write_timeout: Duration::from_secs(5),
            max_connections: 16,
        }
    }
}

pub(crate) struct RequestHead {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) host: Option<String>,
    pub(crate) origin: Option<String>,
    pub(crate) content_length: Option<usize>,
}

pub(crate) async fn read_head(stream: &mut TcpStream) -> Result<(RequestHead, Vec<u8>), ()> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        let read = stream.read(&mut chunk).await.map_err(|_| ())?;
        if read == 0 {
            return Err(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(pos) = find_head_end(&buffer) {
            break pos;
        }
        if buffer.len() > MAX_HEADER_BYTES {
            return Err(());
        }
    };
    if header_end + 4 > MAX_HEADER_BYTES || header_end > MAX_HEADER_BYTES {
        return Err(());
    }
    let head_bytes = &buffer[..header_end + 4];
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut request = httparse::Request::new(&mut headers);
    if !matches!(request.parse(head_bytes), Ok(httparse::Status::Complete(_))) {
        return Err(());
    }
    let method = request.method.ok_or(())?.to_string();
    let path = request.path.ok_or(())?.to_string();
    if !path.starts_with('/')
        || path.len() > 512
        || path.bytes().any(|b| b < 0x21 || b == 0x7f || b == b'#')
    {
        return Err(());
    }
    let mut host = None;
    let mut origin = None;
    let mut content_length = None;
    let mut bad = false;
    for header in request.headers.iter() {
        let name = header.name;
        let value = std::str::from_utf8(header.value).map_err(|_| ())?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("host") {
            if host.replace(value.to_string()).is_some() {
                bad = true;
            }
        } else if name.eq_ignore_ascii_case("origin") {
            if origin.replace(value.to_string()).is_some() {
                bad = true;
            }
        } else if name.eq_ignore_ascii_case("content-length") {
            let parsed: usize = value.parse().map_err(|_| ())?;
            if content_length.replace(parsed).is_some() {
                bad = true;
            }
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            bad = true;
        }
    }
    if bad {
        return Err(());
    }
    let leftover = buffer[header_end + 4..].to_vec();
    Ok((
        RequestHead {
            method,
            path,
            host,
            origin,
            content_length,
        },
        leftover,
    ))
}

fn find_head_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

pub(crate) async fn read_body(
    stream: &mut TcpStream,
    mut prefix: Vec<u8>,
    length: usize,
    max: usize,
) -> Result<Vec<u8>, ()> {
    if length > max {
        return Err(());
    }
    if prefix.len() >= length {
        prefix.truncate(length);
        return Ok(prefix);
    }
    let mut body = vec![0u8; length];
    let have = prefix.len();
    body[..have].copy_from_slice(&prefix);
    prefix.clear();
    stream.read_exact(&mut body[have..]).await.map_err(|_| ())?;
    Ok(body)
}

pub(crate) async fn write_response(
    stream: &mut TcpStream,
    config: &ServerConfig,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> Result<(), ()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        410 => "Gone",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nContent-Security-Policy: {CSP}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut response = Vec::with_capacity(head.len() + body.len());
    response.extend_from_slice(head.as_bytes());
    response.extend_from_slice(body);
    tokio::time::timeout(config.write_timeout, stream.write_all(&response))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}
