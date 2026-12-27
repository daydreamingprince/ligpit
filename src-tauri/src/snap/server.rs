//! The small local HTTP server: one chosen private address, fixed routes,
//! strict headers, bounded connections and short timeouts.

use super::handlers::{handle_done, handle_hello_challenge, handle_hello_proof, handle_piece};
use super::http::{
    read_body, read_head, write_response, MAX_DONE_BODY_BYTES, MAX_HELLO_BODY_BYTES,
    MAX_PIECE_BODY_BYTES, PLACEHOLDER_CSS, PLACEHOLDER_HTML, PLACEHOLDER_JS,
};
pub use super::http::{ServerConfig, CSP};
use super::session::Session;
use std::collections::HashMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerError {
    BadAddress,
    Bind,
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServerError::BadAddress => f.write_str("Phone Snap only binds a private address."),
            ServerError::Bind => f.write_str("Phone Snap could not open its local port."),
        }
    }
}

impl std::error::Error for ServerError {}

/// True for loopback, link-local and private ranges. Never for 0.0.0.0,
/// multicast, broadcast or public addresses.
pub fn is_private_bind_address(ip: Ipv4Addr) -> bool {
    if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() || ip.is_loopback() {
        return ip.is_loopback();
    }
    let octets = ip.octets();
    ip.is_link_local()
        || octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168)
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
}

pub struct RunningServer {
    pub address: SocketAddr,
    shutdown: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    join: Option<tokio::task::JoinHandle<()>>,
}

impl fmt::Debug for RunningServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunningServer")
            .field("address", &self.address)
            .field("stopped", &self.stopped.load(Ordering::SeqCst))
            .finish()
    }
}

impl RunningServer {
    pub fn port(&self) -> u16 {
        self.address.port()
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Stops accepting, closes the listener and drops open connections.
    pub async fn shutdown(mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.await;
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }
}

/// Binds one chosen private IPv4 address on a free port. Never 0.0.0.0.
/// The listener watches the session weakly and closes when it is stopped,
/// expired, dropped, or when the vault switches (by dropping the session).
pub async fn bind(
    session: Arc<Mutex<Session>>,
    ip: Ipv4Addr,
    config: ServerConfig,
) -> Result<RunningServer, ServerError> {
    if !is_private_bind_address(ip) {
        return Err(ServerError::BadAddress);
    }
    let listener = TcpListener::bind(SocketAddr::from((ip, 0)))
        .await
        .map_err(|_| ServerError::Bind)?;
    let address = listener.local_addr().map_err(|_| ServerError::Bind)?;
    let shutdown = Arc::new(AtomicBool::new(false));
    let stopped = Arc::new(AtomicBool::new(false));
    let stopped_task = stopped.clone();
    let shutdown_task = shutdown.clone();
    let weak = Arc::downgrade(&session);
    let semaphore = Arc::new(Semaphore::new(config.max_connections.max(1)));
    let peer_counts: Arc<Mutex<HashMap<IpAddr, usize>>> = Arc::new(Mutex::new(HashMap::new()));
    let join = tokio::spawn(async move {
        let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
        loop {
            if shutdown_task.load(Ordering::SeqCst) || !session_alive(&weak) {
                break;
            }
            let accepted =
                tokio::time::timeout(Duration::from_millis(100), listener.accept()).await;
            let (stream, peer) = match accepted {
                Ok(Ok((stream, peer))) => (stream, peer),
                Ok(Err(_)) => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
                Err(_) => continue,
            };
            if shutdown_task.load(Ordering::SeqCst) {
                break;
            }
            let Some(session) = session_alive_arc(&weak) else {
                break;
            };
            let Ok(permit) = semaphore.clone().try_acquire_owned() else {
                drop(stream);
                continue;
            };
            let peer_ip = peer.ip();
            let max_per_peer = config.max_connections.max(1).min(4);
            let allowed = {
                let mut counts = peer_counts.lock().unwrap_or_else(|p| p.into_inner());
                let count = counts.entry(peer_ip).or_insert(0);
                if *count >= max_per_peer {
                    false
                } else {
                    *count += 1;
                    true
                }
            };
            if !allowed {
                drop(permit);
                drop(stream);
                continue;
            }
            tasks.retain(|task| !task.is_finished());
            let ip_copy = ip;
            let counts_copy = Arc::clone(&peer_counts);
            let task = tokio::spawn(async move {
                let _permit = permit;
                let _ = serve_connection(stream, session, ip_copy, address.port(), config, peer_ip)
                    .await;
                let mut counts = counts_copy.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(count) = counts.get_mut(&peer_ip) {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        counts.remove(&peer_ip);
                    }
                }
            });
            tasks.push(task);
        }
        for task in tasks {
            task.abort();
        }
        stopped_task.store(true, Ordering::SeqCst);
    });
    Ok(RunningServer {
        address,
        shutdown,
        stopped,
        join: Some(join),
    })
}

fn session_alive(weak: &std::sync::Weak<Mutex<Session>>) -> bool {
    let Some(session) = weak.upgrade() else {
        return false;
    };
    let mut guard = session.lock().unwrap_or_else(|p| p.into_inner());
    guard.is_active()
}

fn session_alive_arc(weak: &std::sync::Weak<Mutex<Session>>) -> Option<Arc<Mutex<Session>>> {
    let session = weak.upgrade()?;
    let active = {
        let mut guard = session.lock().unwrap_or_else(|p| p.into_inner());
        guard.is_active()
    };
    active.then_some(session)
}

async fn serve_connection(
    mut stream: TcpStream,
    session: Arc<Mutex<Session>>,
    ip: Ipv4Addr,
    port: u16,
    config: ServerConfig,
    peer: IpAddr,
) -> Result<(), ()> {
    let (head, leftover) =
        match tokio::time::timeout(config.header_timeout, read_head(&mut stream)).await {
            Ok(Ok(pair)) => pair,
            _ => return Err(()),
        };
    let host_expected = format!("{ip}:{port}");
    if head.host.as_deref() != Some(host_expected.as_str()) {
        let _ = write_response(
            &mut stream,
            &config,
            400,
            "application/json",
            b"{\"error\":\"bad_host\"}",
        )
        .await;
        return Ok(());
    }
    if let Some(origin) = &head.origin {
        if origin != &format!("http://{host_expected}") {
            let _ = write_response(
                &mut stream,
                &config,
                403,
                "application/json",
                b"{\"error\":\"bad_origin\"}",
            )
            .await;
            return Ok(());
        }
    }
    let route = (head.method.as_str(), head.path.as_str());
    let max_body = match route {
        ("POST", "/api/hello") => MAX_HELLO_BODY_BYTES,
        ("POST", "/api/piece") => MAX_PIECE_BODY_BYTES,
        ("POST", "/api/done") => MAX_DONE_BODY_BYTES,
        _ => 0,
    };
    let mut body = Vec::new();
    if matches!(route.0, "POST") && matches!(route.1, "/api/hello" | "/api/piece" | "/api/done") {
        let declared = head.content_length.unwrap_or(0);
        if declared > max_body {
            let _ = write_response(
                &mut stream,
                &config,
                413,
                "application/json",
                b"{\"error\":\"too_large\"}",
            )
            .await;
            return Ok(());
        }
        match tokio::time::timeout(
            config.body_timeout,
            read_body(&mut stream, leftover, declared, max_body),
        )
        .await
        {
            Ok(Ok(bytes)) => body = bytes,
            _ => return Err(()),
        }
    }

    let (status, content_type, payload) = match route {
        ("GET", "/") => (
            200,
            "text/html; charset=utf-8",
            PLACEHOLDER_HTML.as_bytes().to_vec(),
        ),
        ("GET", "/app.js") => (
            200,
            "text/javascript; charset=utf-8",
            PLACEHOLDER_JS.as_bytes().to_vec(),
        ),
        ("GET", "/app.css") => (
            200,
            "text/css; charset=utf-8",
            PLACEHOLDER_CSS.as_bytes().to_vec(),
        ),
        ("GET", "/api/hello") => handle_hello_challenge(&session),
        ("POST", "/api/hello") => handle_hello_proof(&session, peer, &body),
        ("POST", "/api/piece") => handle_piece(&session, &body),
        ("POST", "/api/done") => handle_done(&session, &body).await,
        _ => (
            404,
            "application/json",
            b"{\"error\":\"not_found\"}".to_vec(),
        ),
    };
    let _ = write_response(&mut stream, &config, status, content_type, &payload).await;
    let _ = stream.shutdown().await;
    Ok(())
}
