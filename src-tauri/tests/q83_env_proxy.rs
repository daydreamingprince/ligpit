//! q83: the updater's own HTTP client must go to the fixed address, not to a
//! proxy named in the environment. Kept in its own test binary so changing
//! proxy environment variables cannot affect any other test. Loopback only.

use ligpit_lib::updates::{self, CheckOptions, CheckReason, UpdatePolicy};
use serde_json::json;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

struct Listener {
    address: SocketAddr,
    count: Arc<Mutex<usize>>,
    last_line: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Listener {
    fn new(body: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("loopback listener");
        let address = listener.local_addr().expect("local address");
        listener.set_nonblocking(true).expect("nonblocking");
        let count = Arc::new(Mutex::new(0));
        let last_line = Arc::new(Mutex::new(String::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let count_thread = Arc::clone(&count);
        let line_thread = Arc::clone(&last_line);
        let stop_thread = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((socket, _)) => {
                        *count_thread.lock().unwrap_or_else(|p| p.into_inner()) += 1;
                        let _ = socket.set_nonblocking(false);
                        let _ = socket.set_read_timeout(Some(Duration::from_millis(300)));
                        *line_thread.lock().unwrap_or_else(|p| p.into_inner()) =
                            first_line(&socket);
                        write_reply(socket, &body);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            address,
            count,
            last_line,
            stop,
            handle: Some(handle),
        }
    }

    fn count(&self) -> usize {
        *self.count.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn last_line(&self) -> String {
        self.last_line
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn first_line(socket: &TcpStream) -> String {
    let mut socket = socket;
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        match socket.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                bytes.extend_from_slice(&buffer[..read]);
                if bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&bytes)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string()
}

fn write_reply(mut socket: TcpStream, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let _ = socket.write_all(head.as_bytes());
    let _ = socket.write_all(body);
    let _ = socket.flush();
    let _ = socket.shutdown(std::net::Shutdown::Both);
}

fn app_with_updater(pubkey: &str, endpoint: &str) -> tauri::App<tauri::test::MockRuntime> {
    let mut context = tauri::test::mock_context(tauri::test::noop_assets());
    context.config_mut().plugins.0.insert(
        "updater".to_string(),
        json!({
            "pubkey": pubkey,
            "endpoints": [endpoint],
            "requireSignedVersion": true
        }),
    );
    tauri::test::mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .expect("mock app")
}

#[test]
fn environment_proxy_variables_do_not_turn_a_look_into_a_connection_to_another_host() {
    let target = Listener::new(Vec::new());
    let manifest = json!({
        "version": "9.9.9",
        "pub_date": "2026-12-25T00:00:00Z",
        "notes": "Plain invented notes.",
        "platforms": {
            tauri_plugin_updater::target().expect("target"): {
                "url": "https://github.com/daydreamingprince/ligpit/releases/download/v9/pkg",
                "signature": "x"
            }
        }
    })
    .to_string();
    let target = {
        drop(target);
        Listener::new(manifest.into_bytes())
    };
    let proxy = Listener::new(b"proxy should not be used".to_vec());
    let endpoint = format!("http://{}/latest.json", target.address);
    // The caller's environment stands in for a shell or desktop session that
    // exports proxy variables. NO_PROXY is cleared so only the new value applies.
    for name in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ] {
        std::env::remove_var(name);
    }
    std::env::set_var("HTTP_PROXY", format!("http://{}", proxy.address));
    std::env::set_var("http_proxy", format!("http://{}", proxy.address));
    std::env::set_var("HTTPS_PROXY", format!("http://{}", proxy.address));
    std::env::set_var("https_proxy", format!("http://{}", proxy.address));

    let temp = tempfile::tempdir().expect("temp");
    let app_data = temp.path().join("app-data");
    let exe = temp.path().join("app-bundle");
    let policy = UpdatePolicy::default();
    let app = app_with_updater("dummy", &endpoint);
    let opts = CheckOptions {
        pubkey: "dummy",
        endpoint: &endpoint,
        allow_local: true,
        policy: &policy,
        executable_path: Some(&exe),
    };
    let reply = tauri::async_runtime::block_on(updates::run_check(
        app.handle(),
        &app_data,
        CheckReason::Now,
        Some("dummy"),
        "2026-12-25",
        "2026-12-25T09:00:00+08:00",
        &opts,
    ));
    for name in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"] {
        std::env::remove_var(name);
    }
    assert_eq!(reply.result, "found", "the fixed endpoint itself answers");
    assert_eq!(
        proxy.count(),
        0,
        "the proxy received a request: {}",
        proxy.last_line()
    );
    assert_eq!(target.count(), 1, "the fixed endpoint got the one request");
    assert_eq!(target.last_line(), "GET /latest.json HTTP/1.1");
}
