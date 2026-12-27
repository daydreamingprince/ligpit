//! Update checks, download guard and cache tests against a local HTTP server.
//! Every key pair is generated in a temp folder for the test; no private key is
//! kept in the repository. All payloads and notes are invented.

use ligpit_lib::settings;
use ligpit_lib::updates::{
    self, CheckOptions, CheckReason, NextOpenPrepared, UpdateError, UpdatePolicy,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tempfile::TempDir;

mod common;
use common::temp_dir;

#[derive(Debug, Clone)]
struct Captured {
    method: String,
    path: String,
    headers: HashMap<String, String>,
}

#[derive(Clone)]
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    chunks: Vec<(Duration, Vec<u8>)>,
    hold: Option<Arc<ReplyGate>>,
    hold_after_first_chunk: Option<Arc<ReplyGate>>,
    endless: bool,
}

impl Reply {
    fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body: body.into(),
            chunks: Vec::new(),
            hold: None,
            hold_after_first_chunk: None,
            endless: false,
        }
    }

    fn status(status: u16, body: impl Into<Vec<u8>>) -> Self {
        let mut reply = Self::ok(body);
        reply.status = status;
        reply
    }

    fn redirect(location: &str) -> Self {
        let mut reply = Self::status(302, Vec::new());
        reply
            .headers
            .push(("Location".to_string(), location.to_string()));
        reply
    }

    fn hold(mut self, gate: Arc<ReplyGate>) -> Self {
        self.hold = Some(gate);
        self
    }

    fn hold_after_first_chunk(mut self, gate: Arc<ReplyGate>) -> Self {
        self.hold_after_first_chunk = Some(gate);
        self
    }

    fn endless(mut self) -> Self {
        self.endless = true;
        self
    }

    fn chunks(mut self, chunks: Vec<(Duration, Vec<u8>)>) -> Self {
        self.chunks = chunks;
        self
    }
}

struct TestServer {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<Captured>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl TestServer {
    fn new(reply_for: impl Fn(&Captured) -> Reply + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("local listener");
        let address = listener.local_addr().expect("local address");
        listener.set_nonblocking(true).expect("nonblocking");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let requests_thread = Arc::clone(&requests);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((socket, _)) => {
                        let _ = socket.set_nonblocking(false);
                        let captured = read_request(&socket);
                        requests_thread
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push(captured.clone());
                        let reply = reply_for(&captured);
                        write_reply(socket, reply, &stop_thread);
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
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.address, path)
    }

    fn requests(&self) -> Vec<Captured> {
        self.requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Holds a server answer until the test has finished changing settings, with
/// a long safety limit so a broken test fails instead of hanging forever.
struct ReplyGate {
    released: Mutex<bool>,
    wake: Condvar,
}

impl ReplyGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            released: Mutex::new(false),
            wake: Condvar::new(),
        })
    }

    fn wait(&self) {
        let released = self.released.lock().unwrap_or_else(|p| p.into_inner());
        let (released, _) = self
            .wake
            .wait_timeout_while(released, Duration::from_secs(60), |done| !*done)
            .unwrap_or_else(|p| p.into_inner());
        assert!(
            *released,
            "the test did not release the server answer before the safety limit"
        );
    }

    fn release(&self) {
        *self.released.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.wake.notify_all();
    }
}

/// Releases a held answer if the test fails or unwinds before saying so.
struct ReleaseGateOnDrop(Arc<ReplyGate>);

impl Drop for ReleaseGateOnDrop {
    fn drop(&mut self) {
        self.0.release();
    }
}

fn read_request(socket: &TcpStream) -> Captured {
    let mut socket = socket;
    let _ = socket.set_read_timeout(Some(Duration::from_millis(300)));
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
                if bytes.len() > 64 * 1024 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let mut lines = text.split("\r\n");
    let first = lines
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>();
    let method = first.first().copied().unwrap_or_default().to_string();
    let path = first.get(1).copied().unwrap_or_default().to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    Captured {
        method,
        path,
        headers,
    }
}

fn write_reply(mut socket: TcpStream, reply: Reply, stop: &Arc<AtomicBool>) {
    if let Some(gate) = &reply.hold {
        gate.wait();
    }
    let hold_after_first = reply.hold_after_first_chunk.clone();
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nConnection: close\r\n",
        reply.status,
        if reply.status == 200 || reply.status == 204 {
            "OK"
        } else if reply.status == 302 {
            "Found"
        } else {
            "Error"
        }
    );
    for (name, value) in &reply.headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    if reply.chunks.is_empty() && !reply.endless {
        head.push_str(&format!("Content-Length: {}\r\n", reply.body.len()));
    }
    head.push_str("\r\n");
    if socket.write_all(head.as_bytes()).is_err() {
        return;
    }
    let _ = socket.flush();
    if reply.endless {
        let chunk = vec![b'x'; 1024];
        for _ in 0..100_000 {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            if socket.write_all(&chunk).is_err() {
                break;
            }
        }
    } else if reply.chunks.is_empty() {
        let _ = socket.write_all(&reply.body);
    } else {
        for (index, (delay, chunk)) in reply.chunks.into_iter().enumerate() {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            if index == 1 {
                if let Some(gate) = &hold_after_first {
                    gate.wait();
                }
            }
            if delay > Duration::ZERO {
                thread::sleep(delay);
            }
            if socket.write_all(&chunk).is_err() {
                break;
            }
            let _ = socket.flush();
        }
    }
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

fn app_with_updater_version(
    pubkey: &str,
    endpoint: &str,
    version: &str,
) -> tauri::App<tauri::test::MockRuntime> {
    let mut context = tauri::test::mock_context(tauri::test::noop_assets());
    context.package_info_mut().version = version.parse().expect("invented test version");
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

struct TestKey {
    _temp: TempDir,
    public: String,
    private_path: PathBuf,
    password: String,
}

impl TestKey {
    fn new() -> Self {
        let temp = temp_dir("updates-key");
        let private_path = temp.path().join("throwaway.key");
        let cli = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("node_modules")
            .join("@tauri-apps")
            .join("cli")
            .join("tauri.js");
        let password = "invented-test-password".to_string();
        let output = Command::new("node")
            .arg(&cli)
            .args([
                "signer",
                "generate",
                "--write-keys",
                private_path.to_str().unwrap(),
                "--password",
                &password,
                "--force",
                "--ci",
            ])
            .output()
            .expect("run tauri signer generate");
        assert!(output.status.success(), "generate key: {output:?}");
        let public_path = temp.path().join("throwaway.key.pub");
        let public = fs::read_to_string(public_path)
            .expect("public key")
            .trim()
            .to_string();
        Self {
            _temp: temp,
            public,
            private_path,
            password,
        }
    }

    fn sign(&self, bytes: &[u8], version: &str) -> String {
        let file = self._temp.path().join("payload.bin");
        fs::write(&file, bytes).expect("payload");
        let cli = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("node_modules")
            .join("@tauri-apps")
            .join("cli")
            .join("tauri.js");
        let output = Command::new("node")
            .arg(&cli)
            .args([
                "signer",
                "sign",
                "--private-key-path",
                self.private_path.to_str().unwrap(),
                "--password",
                &self.password,
                "--app-version",
                version,
                file.to_str().unwrap(),
            ])
            .output()
            .expect("run tauri signer sign");
        assert!(output.status.success(), "sign payload: {output:?}");
        fs::read_to_string(file.with_extension("bin.sig"))
            .expect("signature file")
            .trim()
            .to_string()
    }
}

fn target() -> String {
    tauri_plugin_updater::target().expect("updater target")
}

fn manifest(version: &str, url: &str, signature: &str, notes: &str) -> String {
    json!({
        "version": version,
        "pub_date": "2026-12-25T00:00:00Z",
        "notes": notes,
        "platforms": {
            target(): { "url": url, "signature": signature }
        }
    })
    .to_string()
}

fn options<'a>(
    pubkey: &'a str,
    endpoint: &'a str,
    policy: &'a UpdatePolicy,
    exe: &'a Path,
) -> CheckOptions<'a> {
    CheckOptions {
        pubkey,
        endpoint,
        allow_local: true,
        policy,
        executable_path: Some(exe),
    }
}

#[test]
fn default_damaged_and_clock_back_settings_never_leave_a_request() {
    let server = TestServer::new(|_| {
        Reply::ok(manifest(
            "0.2.0",
            "http://127.0.0.1:1/package",
            "not-even-a-signature",
            "Sample notes.",
        ))
    });
    let temp = temp_dir("updates-gate");
    let app_data = temp.path().join("app-data");
    let exe = temp.path().join("app-bundle");
    let app = app_with_updater("dummy", &server.url("/latest.json"));
    let policy = UpdatePolicy::default();
    let endpoint = server.url("/latest.json");
    let opts = options("dummy", &endpoint, &policy, &exe);

    let daily = |today: &str| {
        tauri::async_runtime::block_on(updates::run_check(
            app.handle(),
            &app_data,
            CheckReason::Daily,
            Some("dummy"),
            today,
            "2026-12-25T09:00:00+08:00",
            &opts,
        ))
    };

    // Default settings: off, no request.
    let reply = daily("2026-12-25");
    assert_eq!(reply.result, "skipped");
    assert!(server.requests().is_empty());

    // Damaged and unreadable settings: off, no request, bytes untouched.
    fs::create_dir_all(&app_data).expect("app data");
    fs::write(settings::settings_path(&app_data), b"{broken settings").expect("damaged settings");
    let reply = daily("2026-12-26");
    assert_eq!(reply.result, "skipped");
    assert!(server.requests().is_empty());
    assert_eq!(
        fs::read(settings::settings_path(&app_data)).expect("damaged bytes"),
        b"{broken settings"
    );

    // On but already looked today: no request.
    fs::remove_file(settings::settings_path(&app_data)).expect("remove damaged");
    settings::write_settings(
        &app_data,
        &settings::Settings {
            updates_checking: true,
            updates_last_attempt_day: Some("2026-12-26".to_string()),
            ..Default::default()
        },
    )
    .expect("settings");
    let reply = daily("2026-12-26");
    assert_eq!(reply.result, "skipped");
    assert!(server.requests().is_empty());

    // Clock turned back: the saved day is later, so no request today,
    // and today's day is written so tomorrow can look.
    let reply = daily("2026-12-25");
    assert_eq!(reply.result, "skipped");
    assert!(server.requests().is_empty());
    assert_eq!(
        settings::read_settings(&app_data)
            .expect("settings")
            .updates_last_attempt_day
            .as_deref(),
        Some("2026-12-25")
    );

    // A new day while on: exactly one request.
    let reply = daily("2026-12-27");
    assert_eq!(reply.result, "found");
    assert_eq!(reply.release.as_ref().expect("release").version, "0.2.0");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn captured_request_is_plain_and_has_no_id_or_system_name() {
    let server = TestServer::new(|_| {
        Reply::ok(manifest(
            "0.2.0",
            "http://127.0.0.1:1/package",
            "not-even-a-signature",
            "Sample notes.",
        ))
    });
    let temp = temp_dir("updates-capture");
    let app_data = temp.path().join("app-data");
    let exe = temp.path().join("app-bundle");
    let endpoint = server.url("/latest.json");
    let app = app_with_updater("dummy", &endpoint);
    let policy = UpdatePolicy::default();
    let opts = options("dummy", &endpoint, &policy, &exe);
    let reply = tauri::async_runtime::block_on(updates::run_check(
        app.handle(),
        &app_data,
        CheckReason::Now,
        Some("dummy"),
        "2026-12-25",
        "2026-12-25T09:00:00+08:00",
        &opts,
    ));
    assert_eq!(reply.result, "found");
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let captured = &requests[0];
    assert_eq!(captured.method, "GET");
    assert_eq!(captured.path, "/latest.json");
    assert_eq!(
        captured.headers.get("user-agent").map(String::as_str),
        Some("Ligpit")
    );
    assert_eq!(
        captured.headers.get("accept").map(String::as_str),
        Some("application/json")
    );
    assert!(!captured.headers.contains_key("cookie"));
    assert!(!captured.headers.contains_key("referer"));
    assert!(!captured.headers.contains_key("authorization"));
    for (name, value) in &captured.headers {
        assert!(!name.starts_with("x-"), "unexpected header {name}: {value}");
        assert!(
            !value.contains("Ligpit/"),
            "version or id sent in {name}: {value}"
        );
    }
}

#[test]
fn huge_slow_broken_and_redirected_manifests_fail_and_change_nothing() {
    let temp = temp_dir("updates-bad-manifest");
    let app_data = temp.path().join("app-data");
    let exe = temp.path().join("app-bundle");
    let policy = UpdatePolicy {
        manifest_timeout: Duration::from_millis(80),
        ..UpdatePolicy::default()
    };
    let app = app_with_updater("dummy", "https://example.invalid/latest.json");

    let check_with = |reply: Reply| {
        let server = TestServer::new(move |_| reply.clone());
        let endpoint = server.url("/latest.json");
        let opts = options("dummy", &endpoint, &policy, &exe);
        let reply = tauri::async_runtime::block_on(updates::run_check(
            app.handle(),
            &app_data,
            CheckReason::Now,
            Some("dummy"),
            "2026-12-25",
            "2026-12-25T09:00:00+08:00",
            &opts,
        ));
        (reply, server.requests().len())
    };

    // Huge manifest.
    let huge = format!(
        "{{\"notes\":\"{}\"}}",
        "x".repeat(policy.max_manifest_bytes + 10)
    );
    let (reply, requests) = check_with(Reply::ok(huge));
    assert_eq!(reply.result, "failed");
    assert_eq!(requests, 1);

    // Broken JSON.
    let (reply, requests) = check_with(Reply::ok("{not json"));
    assert_eq!(reply.result, "failed");
    assert_eq!(requests, 1);

    // Slow server: its answer waits until the check has already timed out.
    let gate = ReplyGate::new();
    let waiting = Arc::clone(&gate);
    let server = TestServer::new(move |_| {
        Reply::ok(manifest(
            "0.2.0",
            "http://127.0.0.1:1/package",
            "sig",
            "Slow.",
        ))
        .hold(Arc::clone(&waiting))
    });
    let _release_on_drop = ReleaseGateOnDrop(Arc::clone(&gate));
    let endpoint = server.url("/latest.json");
    let opts = options("dummy", &endpoint, &policy, &exe);
    let reply = tauri::async_runtime::block_on(updates::run_check(
        app.handle(),
        &app_data,
        CheckReason::Now,
        Some("dummy"),
        "2026-12-25",
        "2026-12-25T09:00:00+08:00",
        &opts,
    ));
    gate.release();
    assert_eq!(reply.result, "failed");
    assert_eq!(server.requests().len(), 1);

    // Redirect to http.
    let (reply, _) = check_with(Reply::redirect("http://example.invalid/latest.json"));
    assert_eq!(reply.result, "failed");

    // Redirect to another site.
    let (reply, _) = check_with(Reply::redirect("https://example.invalid/latest.json"));
    assert_eq!(reply.result, "failed");

    // No pending update files were left behind.
    assert!(!updates::pending_meta_path(&app_data).exists());
    assert!(!updates::pending_pkg_path(&app_data).exists());
}

#[test]
fn download_accepts_only_the_right_signature_and_leaves_nothing_on_failures() {
    let key = TestKey::new();
    let temp = temp_dir("updates-download");
    let app_data = temp.path().join("app-data");
    let exe = temp.path().join("app-bundle");
    let package = b"invented signed update package bytes".to_vec();
    let signature = key.sign(&package, "0.2.0");
    let policy = UpdatePolicy {
        max_update_bytes: 64,
        download_timeout: Duration::from_secs(2),
        manifest_timeout: Duration::from_secs(2),
        ..UpdatePolicy::default()
    };

    // Good package verifies and saves.
    let served_package = package.clone();
    let server = TestServer::new(move |_| Reply::ok(served_package.clone()));
    let url = server.url("/package.bin");
    let raw: Value = serde_json::from_str(&manifest("0.2.0", &url, &signature, "Notes.")).unwrap();
    let endpoint = server.url("/latest.json");
    let app = app_with_updater(&key.public, &endpoint);
    let opts = options(&key.public, &endpoint, &policy, &exe);
    let (release, bytes) = tauri::async_runtime::block_on(updates::download_release(
        app.handle(),
        &opts,
        &raw,
        "2026-12-25",
        Arc::new(AtomicBool::new(false)),
        |_, _| {},
    ))
    .expect("good download");
    assert_eq!(release.version, "0.2.0");
    assert_eq!(bytes, package);
    let cached = updates::save_cached(&app_data, &release, &bytes, &policy).expect("save cache");
    assert_eq!(cached.version, "0.2.0");
    let prepared = updates::prepare_cached_install(app.handle(), &opts, &app_data, &policy)
        .expect("verify cached");
    assert_eq!(prepared.bytes, package);
    assert!(updates::set_next_open(&app_data, true).is_ok());

    // Changed bytes after saving are thrown away at the next open check.
    fs::write(updates::pending_pkg_path(&app_data), b"changed package").expect("tamper");
    assert!(matches!(
        updates::prepare_next_open(app.handle(), &opts, &app_data, &policy),
        NextOpenPrepared::Discarded
    ));
    assert!(!updates::pending_meta_path(&app_data).exists());
    assert!(!updates::pending_pkg_path(&app_data).exists());
    assert!(
        !settings::read_settings(&app_data)
            .unwrap()
            .updates_next_open
    );

    // Wrong signature: refused, nothing saved.
    let wrong_server = TestServer::new(move |_| Reply::ok(b"different bytes".to_vec()));
    let wrong_url = wrong_server.url("/package.bin");
    let wrong_raw: Value =
        serde_json::from_str(&manifest("0.2.0", &wrong_url, &signature, "Notes.")).unwrap();
    let wrong_endpoint = wrong_server.url("/latest.json");
    let wrong_app = app_with_updater(&key.public, &wrong_endpoint);
    let wrong_opts = options(&key.public, &wrong_endpoint, &policy, &exe);
    let result = tauri::async_runtime::block_on(updates::download_release(
        wrong_app.handle(),
        &wrong_opts,
        &wrong_raw,
        "2026-12-25",
        Arc::new(AtomicBool::new(false)),
        |_, _| {},
    ));
    assert!(matches!(result, Err(UpdateError::BadFile(_))));
    assert!(!updates::pending_pkg_path(&app_data).exists());

    // Huge reply: refused by the size cap.
    let huge_server = TestServer::new(|_| Reply::ok(vec![b'z'; 256]));
    let huge_url = huge_server.url("/package.bin");
    let huge_raw: Value =
        serde_json::from_str(&manifest("0.2.0", &huge_url, &signature, "Notes.")).unwrap();
    let huge_endpoint = huge_server.url("/latest.json");
    let huge_app = app_with_updater(&key.public, &huge_endpoint);
    let huge_opts = options(&key.public, &huge_endpoint, &policy, &exe);
    let result = tauri::async_runtime::block_on(updates::download_release(
        huge_app.handle(),
        &huge_opts,
        &huge_raw,
        "2026-12-25",
        Arc::new(AtomicBool::new(false)),
        |_, _| {},
    ));
    assert!(matches!(result, Err(UpdateError::BadFile(_))));

    // Endless reply: refused by the size cap.
    let endless_server = TestServer::new(|_| Reply::ok(Vec::new()).endless());
    let endless_url = endless_server.url("/package.bin");
    let endless_raw: Value =
        serde_json::from_str(&manifest("0.2.0", &endless_url, &signature, "Notes.")).unwrap();
    let endless_endpoint = endless_server.url("/latest.json");
    let endless_app = app_with_updater(&key.public, &endless_endpoint);
    let endless_opts = options(&key.public, &endless_endpoint, &policy, &exe);
    let result = tauri::async_runtime::block_on(updates::download_release(
        endless_app.handle(),
        &endless_opts,
        &endless_raw,
        "2026-12-25",
        Arc::new(AtomicBool::new(false)),
        |_, _| {},
    ));
    assert!(matches!(result, Err(UpdateError::BadFile(_))));

    // Stop half way: the rest of the body waits until Stop has been recorded.
    let gate = ReplyGate::new();
    let waiting = Arc::clone(&gate);
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let stop_server = TestServer::new(move |_| {
        let _ = started_tx.send(());
        Reply::ok(Vec::new())
            .chunks(vec![
                (Duration::ZERO, b"first".to_vec()),
                (Duration::ZERO, b"second".to_vec()),
                (Duration::ZERO, b"third".to_vec()),
            ])
            .hold_after_first_chunk(Arc::clone(&waiting))
    });
    let _release_on_drop = ReleaseGateOnDrop(Arc::clone(&gate));
    let stop_url = stop_server.url("/package.bin");
    let stop_raw: Value =
        serde_json::from_str(&manifest("0.2.0", &stop_url, &signature, "Notes.")).unwrap();
    let stop_endpoint = stop_server.url("/latest.json");
    let stop_app = app_with_updater(&key.public, &stop_endpoint);
    let stop_opts = options(&key.public, &stop_endpoint, &policy, &exe);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_thread = Arc::clone(&cancel);
    let stopper = thread::spawn(move || {
        started_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the download request should reach the test server");
        cancel_thread.store(true, Ordering::SeqCst);
        gate.release();
    });
    let result = tauri::async_runtime::block_on(updates::download_release(
        stop_app.handle(),
        &stop_opts,
        &stop_raw,
        "2026-12-25",
        cancel,
        |_, _| {},
    ));
    let _ = stopper.join();
    assert!(matches!(result, Err(UpdateError::Stopped)));
    assert_eq!(stop_server.requests().len(), 1);

    // Full disk: the updates folder cannot be created.
    let _ = fs::remove_dir_all(updates::updates_dir(&app_data));
    fs::create_dir_all(&app_data).expect("app data");
    fs::write(updates::updates_dir(&app_data), b"not a folder").expect("blocked updates folder");
    let saved = updates::save_cached(&app_data, &release, &package, &policy);
    assert!(matches!(saved, Err(UpdateError::Storage)));
    assert_eq!(
        saved.expect_err("storage error").message(),
        "Ligpit couldn't save the update in its folder."
    );
}

#[test]
fn mac_replace_rules_refuse_other_folders_disks_translocation_and_unwritable_folders() {
    let good = Path::new("/Applications/Ligpit.app/Contents/MacOS/ligpit");
    assert!(updates::mac_path_rules(good, false, true, false, true));
    assert!(!updates::mac_path_rules(good, false, true, false, false));
    assert!(!updates::mac_path_rules(
        Path::new("/Users/sample/Desktop/Ligpit.app/Contents/MacOS/ligpit"),
        false,
        true,
        false,
        true
    ));
    assert!(!updates::mac_path_rules(
        Path::new("/Volumes/Ligpit/Ligpit.app/Contents/MacOS/ligpit"),
        false,
        true,
        false,
        true
    ));
    assert!(!updates::mac_path_rules(
        Path::new("/private/var/folders/x/AppTranslocation/ABC/d/Ligpit.app/Contents/MacOS/ligpit"),
        false,
        true,
        false,
        true
    ));
    assert!(!updates::mac_path_rules(
        Path::new("/Applications/Ligpit.app/Contents/MacOS/ligpit"),
        false,
        false,
        false,
        true
    ));
    assert!(!updates::mac_path_rules(good, false, true, true, true));
    // Trial builds may replace a copy in a writable temp folder.
    assert!(updates::mac_path_rules(
        Path::new("/tmp/trial/Ligpit.app/Contents/MacOS/ligpit"),
        true,
        true,
        false,
        true
    ));
    assert!(!updates::mac_path_rules(
        Path::new("/Volumes/Ligpit/Ligpit.app/Contents/MacOS/ligpit"),
        true,
        true,
        false,
        true
    ));
}

#[test]
fn update_installed_marker_is_shown_once_and_stale_markers_are_cleared() {
    let temp = temp_dir("updates-installed");
    let app_data = temp.path().join("app-data");
    let endpoint = "https://example.invalid/latest.json";
    let app = app_with_updater("dummy", endpoint);
    updates::mark_installed(&app_data, "0.1.0", "2026-12-25").expect("mark");
    let first = updates::snapshot(app.handle(), &app_data, Some("dummy"), "2026-12-26", None);
    assert_eq!(
        first.installed,
        Some(settings::InstalledUpdate {
            version: "0.1.0".to_string(),
            date: "2026-12-25".to_string()
        })
    );
    // Until acknowledged it is still the one shown state, never lost on a redraw.
    let again = updates::snapshot(app.handle(), &app_data, Some("dummy"), "2026-12-26", None);
    assert_eq!(again.installed, first.installed);
    updates::ack_installed(&app_data).expect("ack");
    let after = updates::snapshot(app.handle(), &app_data, Some("dummy"), "2026-12-26", None);
    assert_eq!(after.installed, None);
}

#[test]
fn slow_look_keeps_checking_and_folder_changes_and_off_means_no_slip() {
    let reply_gate = ReplyGate::new();
    let waiting_gate = Arc::clone(&reply_gate);
    let server = TestServer::new(move |_| {
        waiting_gate.wait();
        Reply::ok(manifest(
            "0.2.0",
            "http://127.0.0.1:1/package",
            "not-even-a-signature",
            "Sample notes.",
        ))
    });
    let temp = temp_dir("updates-slow-look");
    let app_data = temp.path().join("app-data");
    let old_folder = temp.path().join("old-folder");
    let new_folder = temp.path().join("new-folder");
    let exe = temp.path().join("app-bundle");
    let endpoint = server.url("/latest.json");
    let app = app_with_updater("dummy", &endpoint);
    let policy = UpdatePolicy::default();
    let opts = options("dummy", &endpoint, &policy, &exe);
    settings::write_settings(
        &app_data,
        &settings::Settings {
            vault_path: Some(old_folder.clone()),
            updates_checking: true,
            ..Default::default()
        },
    )
    .expect("settings");

    let reply = thread::scope(|scope| {
        let _release_on_drop = ReleaseGateOnDrop(Arc::clone(&reply_gate));
        let handle = app.handle().clone();
        let app_data_ref = &app_data;
        let opts_ref = &opts;
        let worker = scope.spawn(move || {
            tauri::async_runtime::block_on(updates::run_check(
                &handle,
                app_data_ref,
                CheckReason::Daily,
                Some("dummy"),
                "2026-12-25",
                "2026-12-25T09:00:00+08:00",
                opts_ref,
            ))
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while server.requests().is_empty() && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(server.requests().len(), 1);
        // While the look is out: turn checking off and choose another folder.
        // The server holds its answer until both settings are saved.
        updates::save_checking(&app_data, false).expect("switch off");
        settings::update_settings(&app_data, |saved| {
            saved.vault_path = Some(new_folder.clone());
        })
        .expect("folder change");
        reply_gate.release();
        worker.join().expect("look finishes")
    });

    // The look finished after the switch was off: no slip.
    assert_eq!(reply.result, "skipped");
    assert!(reply.release.is_none());
    assert_eq!(server.requests().len(), 1);
    let saved = settings::read_settings(&app_data).expect("saved settings");
    assert!(!saved.updates_checking);
    assert_eq!(saved.vault_path, Some(new_folder));
    assert!(saved.updates_last_checked.is_none());

    // Check now while off still answers.
    let now_server = TestServer::new(|_| {
        Reply::ok(manifest(
            "0.2.0",
            "http://127.0.0.1:1/package",
            "not-even-a-signature",
            "Sample notes.",
        ))
    });
    let now_endpoint = now_server.url("/latest.json");
    let now_exe = temp.path().join("app-bundle");
    let now_opts = options("dummy", &now_endpoint, &policy, &now_exe);
    let reply = tauri::async_runtime::block_on(updates::run_check(
        app.handle(),
        &app_data,
        CheckReason::Now,
        Some("dummy"),
        "2026-12-25",
        "2026-12-25T09:05:00+08:00",
        &now_opts,
    ));
    assert_eq!(reply.result, "found");
    assert_eq!(reply.release.expect("release").version, "0.2.0");
    assert_eq!(now_server.requests().len(), 1);
}

#[test]
fn future_saved_days_are_written_to_today_and_looked_again_tomorrow() {
    let server = TestServer::new(|_| {
        Reply::ok(manifest(
            "0.2.0",
            "http://127.0.0.1:1/package",
            "not-even-a-signature",
            "Sample notes.",
        ))
    });
    let temp = temp_dir("updates-future-day");
    let app_data = temp.path().join("app-data");
    let exe = temp.path().join("app-bundle");
    let endpoint = server.url("/latest.json");
    let app = app_with_updater("dummy", &endpoint);
    let policy = UpdatePolicy::default();
    let opts = options("dummy", &endpoint, &policy, &exe);
    settings::write_settings(
        &app_data,
        &settings::Settings {
            updates_checking: true,
            updates_last_attempt_day: Some("2026-12-27".to_string()),
            updates_first_opened_day: Some("2026-12-28".to_string()),
            ..Default::default()
        },
    )
    .expect("settings");

    let snap = updates::snapshot(app.handle(), &app_data, Some("dummy"), "2026-12-25", None);
    assert_eq!(snap.first_opened_day.as_deref(), Some("2026-12-25"));
    assert_eq!(snap.last_attempt_day.as_deref(), Some("2026-12-25"));
    let saved = settings::read_settings(&app_data).expect("saved");
    assert_eq!(
        saved.updates_last_attempt_day.as_deref(),
        Some("2026-12-25")
    );
    assert_eq!(
        saved.updates_first_opened_day.as_deref(),
        Some("2026-12-25")
    );

    let today = tauri::async_runtime::block_on(updates::run_check(
        app.handle(),
        &app_data,
        CheckReason::Daily,
        Some("dummy"),
        "2026-12-25",
        "2026-12-25T09:00:00+08:00",
        &opts,
    ));
    assert_eq!(today.result, "skipped");
    assert!(server.requests().is_empty());
    let tomorrow = tauri::async_runtime::block_on(updates::run_check(
        app.handle(),
        &app_data,
        CheckReason::Daily,
        Some("dummy"),
        "2026-12-26",
        "2026-12-26T09:00:00+08:00",
        &opts,
    ));
    assert_eq!(tomorrow.result, "found");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn download_fails_after_silence_and_stops_without_new_bytes() {
    let key = TestKey::new();
    let temp = temp_dir("updates-silence");
    let app_data = temp.path().join("app-data");
    let exe = temp.path().join("app-bundle");
    let package = b"invented signed update package bytes".to_vec();
    let signature = key.sign(&package, "0.2.0");
    let policy = UpdatePolicy {
        download_timeout: Duration::from_millis(150),
        manifest_timeout: Duration::from_secs(2),
        max_update_bytes: 64,
        ..UpdatePolicy::default()
    };
    let gate = ReplyGate::new();
    let first = package.clone();
    let waiting = Arc::clone(&gate);
    let server = TestServer::new(move |_| {
        Reply::ok(Vec::new())
            .chunks(vec![
                (Duration::ZERO, first[..8].to_vec()),
                (Duration::ZERO, first[8..].to_vec()),
            ])
            .hold(Arc::clone(&waiting))
    });
    let _release_on_drop = ReleaseGateOnDrop(Arc::clone(&gate));
    let url = server.url("/package.bin");
    let raw: Value = serde_json::from_str(&manifest("0.2.0", &url, &signature, "Notes.")).unwrap();
    let endpoint = server.url("/latest.json");
    let app = app_with_updater(&key.public, &endpoint);
    let opts = options(&key.public, &endpoint, &policy, &exe);
    let started = std::time::Instant::now();
    let result = tauri::async_runtime::block_on(updates::download_release(
        app.handle(),
        &opts,
        &raw,
        "2026-12-25",
        Arc::new(AtomicBool::new(false)),
        |_, _| {},
    ));
    let elapsed = started.elapsed();
    gate.release();
    assert!(matches!(result, Err(UpdateError::Offline)));
    assert!(elapsed < Duration::from_millis(450), "waited {elapsed:?}");
    drop(server);

    // No bytes at all after the headers: Stop acts well within a second.
    let stop_policy = UpdatePolicy {
        download_timeout: Duration::from_secs(10),
        ..policy.clone()
    };
    let late_package = package.clone();
    let stop_gate = ReplyGate::new();
    let waiting = Arc::clone(&stop_gate);
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let stop_server = TestServer::new(move |_| {
        let _ = started_tx.send(());
        Reply::ok(Vec::new())
            .chunks(vec![(Duration::ZERO, late_package.clone())])
            .hold(Arc::clone(&waiting))
    });
    let _stop_release_on_drop = ReleaseGateOnDrop(Arc::clone(&stop_gate));
    let stop_url = stop_server.url("/package.bin");
    let stop_raw: Value =
        serde_json::from_str(&manifest("0.2.0", &stop_url, &signature, "Notes.")).unwrap();
    let stop_endpoint = stop_server.url("/latest.json");
    let stop_app = app_with_updater(&key.public, &stop_endpoint);
    let stop_opts = options(&key.public, &stop_endpoint, &stop_policy, &exe);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_thread = Arc::clone(&cancel);
    let stopper = thread::spawn(move || {
        started_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the download request should reach the test server");
        cancel_thread.store(true, Ordering::SeqCst);
        stop_gate.release();
    });
    let started = std::time::Instant::now();
    let result = tauri::async_runtime::block_on(updates::download_release(
        stop_app.handle(),
        &stop_opts,
        &stop_raw,
        "2026-12-25",
        cancel,
        |_, _| {},
    ));
    let elapsed = started.elapsed();
    let _ = stopper.join();
    assert!(matches!(result, Err(UpdateError::Stopped)));
    assert!(elapsed < Duration::from_millis(450), "waited {elapsed:?}");
    assert_eq!(stop_server.requests().len(), 1);
    let _ = fs::remove_dir_all(&app_data);
}

#[test]
fn kept_file_same_or_older_than_running_ligpit_is_dropped_silently() {
    let temp = temp_dir("updates-old-cache");
    let app_data = temp.path().join("app-data");
    let endpoint = "https://example.invalid/latest.json";
    let app = app_with_updater("dummy", endpoint);
    let policy = UpdatePolicy::default();
    let opts = CheckOptions {
        pubkey: "dummy",
        endpoint,
        allow_local: true,
        policy: &policy,
        executable_path: None,
    };
    for old_version in ["0.1.0", "0.0.9"] {
        let raw: Value = serde_json::from_str(&manifest(
            old_version,
            "https://github.com/daydreamingprince/ligpit/releases/download/v0/latest.pkg",
            "sig",
            "Old notes.",
        ))
        .unwrap();
        let release = updates::FoundRelease {
            version: old_version.to_string(),
            date: "2026-12-25".to_string(),
            notes: "Old notes.".to_string(),
            raw_json: raw,
        };
        updates::save_cached(&app_data, &release, b"old package bytes", &policy).expect("save");
        updates::set_next_open(&app_data, true).expect("next open");
        let snap = updates::snapshot(app.handle(), &app_data, Some("dummy"), "2026-12-25", None);
        assert!(snap.cached.is_none());
        assert!(!snap.next_open);
        assert!(!updates::pending_meta_path(&app_data).exists());
        assert!(!updates::pending_pkg_path(&app_data).exists());
        assert!(
            !settings::read_settings(&app_data)
                .expect("settings")
                .updates_next_open
        );
        assert!(matches!(
            updates::prepare_next_open(app.handle(), &opts, &app_data, &policy),
            NextOpenPrepared::NotSet
        ));
        assert!(!updates::pending_pkg_path(&app_data).exists());
    }

    // A newer kept file is still offered and stays.
    let raw: Value = serde_json::from_str(&manifest(
        "0.2.0",
        "https://github.com/daydreamingprince/ligpit/releases/download/v0/latest.pkg",
        "sig",
        "New notes.",
    ))
    .unwrap();
    let release = updates::FoundRelease {
        version: "0.2.0".to_string(),
        date: "2026-12-25".to_string(),
        notes: "New notes.".to_string(),
        raw_json: raw,
    };
    updates::save_cached(&app_data, &release, b"new package bytes", &policy).expect("save new");
    updates::set_next_open(&app_data, true).expect("next open");
    let snap = updates::snapshot(app.handle(), &app_data, Some("dummy"), "2026-12-25", None);
    assert_eq!(snap.cached.expect("newer cached").version, "0.2.0");
    assert!(snap.next_open);
}

#[test]
fn local_trial_address_and_key_only_work_in_a_trial_build() {
    let old_endpoint = std::env::var_os("LIGPIT_UPDATE_TRIAL_ENDPOINT");
    let old_key = std::env::var_os("LIGPIT_UPDATE_TRIAL_PUBLIC_KEY");
    let local = "http://127.0.0.1:43210/latest.json";
    let trial_key = "untrusted comment: minisign public key: TESTKEY\nAAAA";
    std::env::set_var("LIGPIT_UPDATE_TRIAL_ENDPOINT", local);
    std::env::set_var("LIGPIT_UPDATE_TRIAL_PUBLIC_KEY", trial_key);

    #[cfg(feature = "update-trial")]
    {
        assert_eq!(updates::configured_endpoint(), local);
        assert_eq!(
            updates::resolve_public_key(Some(updates::PUBLIC_KEY_PLACEHOLDER)).as_deref(),
            Some(trial_key)
        );
        std::env::set_var(
            "LIGPIT_UPDATE_TRIAL_ENDPOINT",
            "https://example.invalid/latest.json",
        );
        assert_eq!(updates::configured_endpoint(), updates::UPDATE_ENDPOINT);
    }
    #[cfg(not(feature = "update-trial"))]
    {
        assert_eq!(updates::configured_endpoint(), updates::UPDATE_ENDPOINT);
        assert_eq!(
            updates::resolve_public_key(Some(updates::PUBLIC_KEY_PLACEHOLDER)),
            None
        );
        assert_eq!(
            updates::resolve_public_key(Some(trial_key)).as_deref(),
            Some(trial_key)
        );
    }

    match old_endpoint {
        Some(value) => std::env::set_var("LIGPIT_UPDATE_TRIAL_ENDPOINT", value),
        None => std::env::remove_var("LIGPIT_UPDATE_TRIAL_ENDPOINT"),
    }
    match old_key {
        Some(value) => std::env::set_var("LIGPIT_UPDATE_TRIAL_PUBLIC_KEY", value),
        None => std::env::remove_var("LIGPIT_UPDATE_TRIAL_PUBLIC_KEY"),
    }
}

#[cfg(feature = "update-trial")]
#[test]
fn trial_look_failure_child() {
    if std::env::var_os("LIGPIT_TRIAL_LOOK_CHILD").is_none() {
        return;
    }
    let server = TestServer::new(|_| Reply::ok("{not json"));
    let temp = temp_dir("updates-trial-log-child");
    let app_data = temp.path().join("app-data");
    let exe = temp.path().join("app-bundle");
    let endpoint = server.url("/latest.json");
    let app = app_with_updater("dummy", &endpoint);
    let policy = UpdatePolicy::default();
    let opts = options("dummy", &endpoint, &policy, &exe);
    let reply = tauri::async_runtime::block_on(updates::run_check(
        app.handle(),
        &app_data,
        CheckReason::Now,
        Some("dummy"),
        "2026-12-25",
        "2026-12-25T09:00:00+08:00",
        &opts,
    ));
    assert_eq!(reply.result, "failed");
}

#[cfg(feature = "update-trial")]
#[test]
fn trial_build_prints_why_a_look_failed() {
    let exe = std::env::current_exe().expect("test binary");
    let output = Command::new(exe)
        .args(["--exact", "trial_look_failure_child", "--nocapture"])
        .env("LIGPIT_TRIAL_LOOK_CHILD", "1")
        .output()
        .expect("run child test");
    assert!(output.status.success(), "child failed: {output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("update trial: look failed") && stderr.contains("not valid JSON"),
        "missing trial look reason in stderr: {stderr}"
    );
}

#[test]
fn app_and_updater_settings_changes_side_by_side_never_lose_a_key() {
    let temp = temp_dir("updates-shared-settings");
    let app_data = temp.path().join("app-data");
    let initial = settings::Settings {
        vault_path: Some(PathBuf::from("/invented/Ligpit")),
        mute: false,
        text_size: settings::TextSize::new(100),
        ..settings::Settings::default()
    };
    settings::write_settings(&app_data, &initial).expect("write initial settings");
    settings::update_settings(&app_data, |saved| {
        saved
            .extra
            .insert("fromNewer".to_string(), json!({"keep": true}));
    })
    .expect("write a field this version does not know");

    let rounds = 60usize;
    let barrier = Arc::new(Barrier::new(3));
    let app_thread = {
        let app_data = app_data.clone();
        let barrier = Arc::clone(&barrier);
        thread::spawn(move || {
            barrier.wait();
            for i in 1..=rounds {
                settings::set_mute(&app_data, i % 2 == 0).expect("mute write");
                settings::set_text_size(&app_data, if i % 2 == 0 { 115 } else { 130 })
                    .expect("text size write");
                settings::update_settings(&app_data, |saved| {
                    saved.vault_path = Some(PathBuf::from(format!("/invented/Ligpit-{i}")));
                    saved.extra.insert("ours".to_string(), json!(i));
                })
                .expect("our settings write");
            }
        })
    };
    let updater_thread = {
        let app_data = app_data.clone();
        let barrier = Arc::clone(&barrier);
        thread::spawn(move || {
            barrier.wait();
            for i in 1..=rounds {
                updates::save_checking(&app_data, i % 2 == 0).expect("checking write");
                if i % 3 == 0 {
                    updates::save_answer(&app_data, true).expect("answer write");
                }
                updates::mark_installed(&app_data, "9.9.9", "2026-12-25").expect("marker write");
                updates::ack_installed(&app_data).expect("ack write");
                settings::update_settings(&app_data, |saved| {
                    saved.extra.insert("theirs".to_string(), json!(i));
                })
                .expect("updater settings write");
            }
        })
    };
    barrier.wait();
    app_thread.join().expect("app settings thread");
    updater_thread.join().expect("updater settings thread");

    let saved = settings::read_settings(&app_data).expect("read saved settings");
    assert_eq!(saved.vault_path, Some(PathBuf::from("/invented/Ligpit-60")));
    assert!(saved.mute);
    assert_eq!(saved.text_size.percent(), 115);
    assert_eq!(saved.extra.get("fromNewer"), Some(&json!({"keep": true})));
    assert_eq!(saved.extra.get("ours"), Some(&json!(60)));
    assert_eq!(saved.extra.get("theirs"), Some(&json!(60)));
    assert!(saved.updates_asked);
    assert!(saved.updates_installed.is_none());
}

#[test]
fn closing_or_quitting_during_a_download_saves_no_update_and_leaves_no_partial_files() {
    // A slow download cancelled the way quitting ends it: nothing is saved.
    let key = TestKey::new();
    let temp = temp_dir("updates-close-download");
    let app_data = temp.path().join("app-data");
    let exe = temp.path().join("app-bundle");
    let package = b"invented signed update package bytes".to_vec();
    let signature = key.sign(&package, "0.2.0");
    let policy = UpdatePolicy {
        max_update_bytes: 64,
        download_timeout: Duration::from_secs(2),
        manifest_timeout: Duration::from_secs(2),
        ..UpdatePolicy::default()
    };
    let first = package.clone();
    let gate = ReplyGate::new();
    let waiting = Arc::clone(&gate);
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let server = TestServer::new(move |_| {
        let _ = started_tx.send(());
        Reply::ok(Vec::new())
            .chunks(vec![
                (Duration::ZERO, first[..8].to_vec()),
                (Duration::ZERO, first[8..].to_vec()),
            ])
            .hold_after_first_chunk(Arc::clone(&waiting))
    });
    let _release_on_drop = ReleaseGateOnDrop(Arc::clone(&gate));
    let url = server.url("/package.bin");
    let raw: Value = serde_json::from_str(&manifest("0.2.0", &url, &signature, "Notes.")).unwrap();
    let endpoint = server.url("/latest.json");
    let app = app_with_updater(&key.public, &endpoint);
    let opts = options(&key.public, &endpoint, &policy, &exe);
    let cancel = Arc::new(AtomicBool::new(false));
    let closer = {
        let cancel = Arc::clone(&cancel);
        thread::spawn(move || {
            started_rx
                .recv_timeout(Duration::from_secs(60))
                .expect("the download request should reach the test server");
            cancel.store(true, Ordering::SeqCst);
            gate.release();
        })
    };
    let started = std::time::Instant::now();
    let result = tauri::async_runtime::block_on(updates::download_release(
        app.handle(),
        &opts,
        &raw,
        "2026-12-25",
        cancel,
        |_, _| {},
    ));
    let _ = closer.join();
    assert!(matches!(result, Err(UpdateError::Stopped)));
    assert!(started.elapsed() < Duration::from_millis(400));
    assert_eq!(server.requests().len(), 1);
    assert!(!updates::pending_meta_path(&app_data).exists());
    assert!(!updates::pending_pkg_path(&app_data).exists());
    let snap = updates::snapshot(
        app.handle(),
        &app_data,
        Some(&key.public),
        "2026-12-25",
        Some(&exe),
    );
    assert!(snap.installed.is_none());
    assert!(snap.cached.is_none());
    assert!(!snap.next_open);

    // A quit during the atomic save can leave a temporary file behind. The
    // next look and exit clean it up, and no half-saved update is offered.
    let dir = updates::updates_dir(&app_data);
    fs::create_dir_all(&dir).expect("updates folder");
    fs::write(
        dir.join(".pending.pkg.part-4242-0000000000000001"),
        b"half a package",
    )
    .expect("stale temp file");
    let after = updates::snapshot(
        app.handle(),
        &app_data,
        Some(&key.public),
        "2026-12-25",
        Some(&exe),
    );
    assert!(after.installed.is_none());
    assert!(after.cached.is_none());
    let leftovers: Vec<String> = fs::read_dir(&dir)
        .expect("read updates folder")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        leftovers.is_empty(),
        "a quit during a download must not leave files behind: {leftovers:?}"
    );
}

#[test]
fn installed_0_2_handles_missing_older_and_damaged_latest_manifest() {
    let policy = UpdatePolicy::default();
    let temp = temp_dir("updates-installed-0-2");
    let exe = temp.path().join("app-bundle");

    // The newest release disappears: GitHub's /releases/latest has nothing.
    let missing = TestServer::new(|_| Reply::status(404, b"not found".to_vec()));
    let app_data = temp.path().join("app-missing");
    let endpoint = missing.url("/latest.json");
    let app = app_with_updater_version("dummy", &endpoint, "0.2.0");
    let opts = options("dummy", &endpoint, &policy, &exe);
    settings::write_settings(
        &app_data,
        &settings::Settings {
            updates_checking: true,
            updates_asked: true,
            ..Default::default()
        },
    )
    .expect("settings");
    let reply = tauri::async_runtime::block_on(updates::run_check(
        app.handle(),
        &app_data,
        CheckReason::Now,
        Some("dummy"),
        "2026-12-26",
        "2026-12-26T09:00:00+08:00",
        &opts,
    ));
    assert_eq!(reply.result, "failed");
    assert!(reply.attempted);
    assert!(reply.release.is_none());
    assert!(reply.at.is_none());
    assert_eq!(missing.requests().len(), 1);
    assert!(!updates::pending_meta_path(&app_data).exists());
    assert!(!updates::pending_pkg_path(&app_data).exists());
    let saved = settings::read_settings(&app_data).expect("settings");
    assert!(saved.updates_checking);
    assert_eq!(
        saved.updates_last_attempt_day.as_deref(),
        Some("2026-12-26")
    );
    assert!(saved.updates_last_checked.is_none());

    // A daily look after the gone release waits for tomorrow, not a tight loop.
    let again = tauri::async_runtime::block_on(updates::run_check(
        app.handle(),
        &app_data,
        CheckReason::Daily,
        Some("dummy"),
        "2026-12-26",
        "2026-12-26T09:05:00+08:00",
        &opts,
    ));
    assert_eq!(again.result, "skipped");
    assert_eq!(missing.requests().len(), 1);

    // The newest release is older than installed 0.2.0: no downgrade.
    let older = TestServer::new(|_| {
        Reply::ok(manifest(
            "0.1.0",
            "https://github.com/daydreamingprince/ligpit/releases/download/v0.1.0/pkg",
            "not-a-signature",
            "Older notes.",
        ))
    });
    let app_data = temp.path().join("app-older");
    let endpoint = older.url("/latest.json");
    let app = app_with_updater_version("dummy", &endpoint, "0.2.0");
    let opts = options("dummy", &endpoint, &policy, &exe);
    let reply = tauri::async_runtime::block_on(updates::run_check(
        app.handle(),
        &app_data,
        CheckReason::Now,
        Some("dummy"),
        "2026-12-26",
        "2026-12-26T09:00:00+08:00",
        &opts,
    ));
    assert_eq!(reply.result, "newest");
    assert!(reply.release.is_none());
    assert_eq!(reply.at.as_deref(), Some("2026-12-26T09:00:00+08:00"));
    assert_eq!(older.requests().len(), 1);
    assert!(!updates::pending_meta_path(&app_data).exists());
    assert!(!updates::pending_pkg_path(&app_data).exists());

    // A newer latest.json with the extra size field (as the release scripts write) is accepted.
    let with_size = TestServer::new(|_| {
        Reply::ok(
            serde_json::json!({
                "version": "0.3.0",
                "pub_date": "2026-12-26T00:00:00Z",
                "notes": "Newer notes.",
                "platforms": {
                    target(): {
                        "url": "https://github.com/daydreamingprince/ligpit/releases/download/v0.3.0/pkg",
                        "signature": "not-a-signature",
                        "size": 1234
                    }
                }
            })
            .to_string(),
        )
    });
    let app_data = temp.path().join("app-with-size");
    let endpoint = with_size.url("/latest.json");
    let app = app_with_updater_version("dummy", &endpoint, "0.2.0");
    let opts = options("dummy", &endpoint, &policy, &exe);
    let reply = tauri::async_runtime::block_on(updates::run_check(
        app.handle(),
        &app_data,
        CheckReason::Now,
        Some("dummy"),
        "2026-12-26",
        "2026-12-26T09:00:00+08:00",
        &opts,
    ));
    assert_eq!(reply.result, "found");
    assert_eq!(reply.release.expect("newer release").version, "0.3.0");
    assert_eq!(with_size.requests().len(), 1);

    // A damaged latest.json is refused and never offered.
    let damaged_bodies = [
        b"{not json".to_vec(),
        br#"{"version":"0.3.0","pub_date":"2026-12-26T00:00:00Z","notes":"Notes.","platforms":{}}"#.to_vec(),
        br#"{"version":"0.3.0","pub_date":"2026-12-26T00:00:00Z","notes":"Notes.","platforms":{"darwin-aarch64":{"url":"https://example.invalid/bad"}}}"#.to_vec(),
        b"[]".to_vec(),
    ];
    for (index, body) in damaged_bodies.into_iter().enumerate() {
        let server = TestServer::new(move |_| Reply::ok(body.clone()));
        let app_data = temp.path().join(format!("app-damaged-{index}"));
        let endpoint = server.url("/latest.json");
        let app = app_with_updater_version("dummy", &endpoint, "0.2.0");
        let opts = options("dummy", &endpoint, &policy, &exe);
        let reply = tauri::async_runtime::block_on(updates::run_check(
            app.handle(),
            &app_data,
            CheckReason::Now,
            Some("dummy"),
            "2026-12-26",
            "2026-12-26T09:00:00+08:00",
            &opts,
        ));
        assert_eq!(reply.result, "failed", "damaged case {index}");
        assert!(reply.release.is_none(), "damaged case {index}");
        assert_eq!(server.requests().len(), 1, "damaged case {index}");
        assert!(!updates::pending_meta_path(&app_data).exists());
        assert!(!updates::pending_pkg_path(&app_data).exists());
    }
}

#[test]
fn removing_the_cached_update_leaves_no_updates_folder_behind() {
    let temp = temp_dir("updates-clean-folder");
    let app_data = temp.path().join("app-data");
    let policy = UpdatePolicy::default();
    let raw: Value = serde_json::from_str(&manifest(
        "0.2.0",
        "https://github.com/daydreamingprince/ligpit/releases/download/v0.2.0/pkg",
        "sig",
        "Notes.",
    ))
    .unwrap();
    let release = updates::FoundRelease {
        version: "0.2.0".to_string(),
        date: "2026-12-26".to_string(),
        notes: "Notes.".to_string(),
        raw_json: raw,
    };
    updates::save_cached(&app_data, &release, b"invented bytes", &policy).expect("cache");
    assert!(updates::updates_dir(&app_data).is_dir());
    updates::remove_cached(&app_data);
    assert!(!updates::pending_meta_path(&app_data).exists());
    assert!(!updates::pending_pkg_path(&app_data).exists());
    assert!(
        !updates::updates_dir(&app_data).exists(),
        "the updates folder must not stay behind empty after an update is installed or thrown away"
    );
}

#[test]
fn installed_0_2_keeps_a_verified_cached_update_when_latest_manifest_is_missing_or_damaged() {
    let temp = temp_dir("updates-installed-0-2-cache");
    let policy = UpdatePolicy::default();
    let exe = temp.path().join("app-bundle");
    for (label, reply) in [
        ("missing", Reply::status(404, b"not found".to_vec())),
        ("damaged", Reply::ok(b"{not json".to_vec())),
    ] {
        let server = TestServer::new(move |_| reply.clone());
        let endpoint = server.url("/latest.json");
        let app_data = temp.path().join(format!("app-{label}"));
        let app = app_with_updater_version("dummy", &endpoint, "0.2.0");
        settings::write_settings(
            &app_data,
            &settings::Settings {
                updates_checking: true,
                updates_asked: true,
                ..Default::default()
            },
        )
        .expect("settings");
        let raw: Value = serde_json::from_str(&manifest(
            "0.3.0",
            "https://github.com/daydreamingprince/ligpit/releases/download/v0.3.0/pkg",
            "not-a-signature",
            "Cached notes.",
        ))
        .unwrap();
        let release = updates::FoundRelease {
            version: "0.3.0".to_string(),
            date: "2026-12-26".to_string(),
            notes: "Cached notes.".to_string(),
            raw_json: raw,
        };
        updates::save_cached(&app_data, &release, b"verified bytes", &policy).expect("cache");
        updates::set_next_open(&app_data, true).expect("next open");
        let opts = options("dummy", &endpoint, &policy, &exe);
        let reply = tauri::async_runtime::block_on(updates::run_check(
            app.handle(),
            &app_data,
            CheckReason::Now,
            Some("dummy"),
            "2026-12-26",
            "2026-12-26T09:00:00+08:00",
            &opts,
        ));
        assert_eq!(reply.result, "failed", "{label}");
        let snap = updates::snapshot(
            app.handle(),
            &app_data,
            Some("dummy"),
            "2026-12-26",
            Some(&exe),
        );
        assert_eq!(
            snap.cached.expect("cached update kept").version,
            "0.3.0",
            "{label}"
        );
        assert!(snap.next_open, "{label}");
        assert!(updates::pending_meta_path(&app_data).is_file(), "{label}");
        assert!(updates::pending_pkg_path(&app_data).is_file(), "{label}");
    }
}

#[test]
fn choosing_next_open_without_a_kept_update_is_refused_and_saves_nothing() {
    let temp = temp_dir("updates-next-open-none");
    let app_data = temp.path().join("app-data");
    let error = updates::set_next_open(&app_data, true).expect_err("no kept update to use");
    assert_eq!(error.code(), "noUpdate");
    assert!(
        !settings::read_settings(&app_data)
            .expect("settings")
            .updates_next_open
    );
    updates::set_next_open(&app_data, false).expect("clearing a next-open choice works");
}

#[test]
fn an_update_that_did_not_finish_is_told_until_it_was_seen() {
    let temp = temp_dir("updates-unfinished");
    let app_data = temp.path().join("app-data");
    let app = app_with_updater("dummy", "https://example.invalid/latest.json");
    updates::mark_installed(&app_data, "9.9.9", "2026-12-25").expect("mark");
    let look = || updates::snapshot(app.handle(), &app_data, Some("dummy"), "2026-12-26", None);
    let first = look();
    assert_eq!(first.installed, None);
    assert_eq!(
        first.unfinished.map(|update| update.version),
        Some("9.9.9".to_string())
    );
    // A start nobody saw (hidden at login) does not use the news up.
    assert!(look().unfinished.is_some());
    updates::ack_installed(&app_data).expect("seen");
    assert_eq!(look().unfinished, None);

    // A mark older than this copy is only stale.
    updates::mark_installed(&app_data, "0.0.1", "2026-12-25").expect("mark");
    assert_eq!(look().unfinished, None);
    assert!(settings::read_settings(&app_data)
        .expect("settings")
        .updates_installed
        .is_none());
}

#[test]
fn an_old_copy_opened_beside_a_windows_installer_says_nothing_and_keeps_the_mark() {
    let temp = temp_dir("updates-installing");
    let app_data = temp.path().join("app-data");
    let app = app_with_updater("dummy", "https://example.invalid/latest.json");
    updates::mark_installed(&app_data, "9.9.9", "2026-12-25").expect("mark");
    updates::note_installer_started(&app_data).expect("started");
    let snap = updates::snapshot(app.handle(), &app_data, Some("dummy"), "2026-12-26", None);
    // Elsewhere the install is Ligpit's own work, so a new start means it ended.
    assert_eq!(snap.unfinished.is_none(), cfg!(windows));
    assert_eq!(snap.installed, None);
    assert!(settings::read_settings(&app_data)
        .expect("settings")
        .updates_installed
        .is_some());
}

#[test]
fn a_kept_download_that_cannot_be_loaded_is_not_tried_again_at_the_next_open() {
    let temp = temp_dir("updates-unloadable");
    let app_data = temp.path().join("app-data");
    let endpoint = "https://example.invalid/latest.json";
    let app = app_with_updater("dummy", endpoint);
    let policy = UpdatePolicy::default();
    let opts = CheckOptions {
        pubkey: "dummy",
        endpoint,
        allow_local: true,
        policy: &policy,
        executable_path: None,
    };
    let raw: Value = serde_json::from_str(&manifest(
        "9.9.9",
        "https://github.com/daydreamingprince/ligpit/releases/download/v9/latest.pkg",
        "sig",
        "Notes.",
    ))
    .expect("manifest");
    let release = updates::FoundRelease {
        version: "9.9.9".to_string(),
        date: "2026-12-25".to_string(),
        notes: "Notes.".to_string(),
        raw_json: raw,
    };
    updates::save_cached(&app_data, &release, b"damaged package", &policy).expect("save");
    updates::set_next_open(&app_data, true).expect("next open");
    assert!(matches!(
        updates::prepare_next_open(app.handle(), &opts, &app_data, &policy),
        NextOpenPrepared::Discarded
    ));
    assert!(matches!(
        updates::prepare_next_open(app.handle(), &opts, &app_data, &policy),
        NextOpenPrepared::NotSet
    ));
}
