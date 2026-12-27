//! q83: what leaves the computer with the updater. These tests fill the gaps
//! left by tests/updates.rs without changing its tests. Every payload, key,
//! path and word is invented; all servers bind loopback only.

use ligpit_lib::settings;
use ligpit_lib::updates::{self, CheckOptions, CheckReason, FoundRelease, UpdatePolicy};
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

mod common;
use common::temp_dir;

#[derive(Debug, Clone)]
struct RawRequest {
    raw: String,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

struct RawServer {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<RawRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl RawServer {
    fn new(reply: impl Fn(&RawRequest) -> (u16, Vec<u8>, Vec<u8>) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("loopback listener");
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
                        let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));
                        let request = read_raw_request(&socket);
                        let (status, extra_headers, body) = reply(&request);
                        requests_thread
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push(request);
                        write_raw_reply(socket, status, &extra_headers, &body);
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

    fn requests(&self) -> Vec<RawRequest> {
        self.requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl Drop for RawServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_raw_request(socket: &TcpStream) -> RawRequest {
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
                if bytes.len() > 64 * 1024 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    let mut lines = raw.split("\r\n");
    let first = lines
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>();
    let method = first.first().copied().unwrap_or_default().to_string();
    let path = first.get(1).copied().unwrap_or_default().to_string();
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    RawRequest {
        raw,
        method,
        path,
        headers,
    }
}

fn write_raw_reply(mut socket: TcpStream, status: u16, headers: &[u8], body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status} {}\r\nConnection: close\r\nContent-Length: {}\r\n",
        if status == 200 { "OK" } else { "Error" },
        body.len()
    );
    let _ = socket.write_all(head.as_bytes());
    let _ = socket.write_all(headers);
    let _ = socket.write_all(b"\r\n");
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
fn manifest_and_package_requests_hold_only_the_plain_method_path_and_headers() {
    let package = b"invented package bytes".to_vec();
    let package_reply = package.clone();
    let server = RawServer::new(move |request| {
        if request.path == "/latest.json" {
            let body = manifest(
                "9.9.9",
                &format!(
                    "http://{}/package.bin",
                    request
                        .headers
                        .iter()
                        .find(|(name, _)| name == "host")
                        .unwrap()
                        .1
                ),
                "not-even-a-signature",
                "Sample notes.",
            )
            .into_bytes();
            (200, b"Content-Type: application/json\r\n".to_vec(), body)
        } else {
            (
                200,
                b"Content-Type: application/octet-stream\r\n".to_vec(),
                package_reply.clone(),
            )
        }
    });
    let temp = temp_dir("q83-exact-request");
    let app_data = temp.path().join("app-data");
    let exe = temp.path().join("app-bundle");
    let policy = UpdatePolicy::default();
    let endpoint = server.url("/latest.json");
    let app = app_with_updater("dummy", &endpoint);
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

    // A manifest request has exactly the three ordinary headers and nothing else.
    let requests = server.requests();
    assert_eq!(requests.len(), 1, "one manifest request, nothing else");
    let manifest_request = &requests[0];
    assert_eq!(manifest_request.method, "GET");
    assert_eq!(manifest_request.path, "/latest.json");
    let mut manifest_headers = manifest_request.headers.clone();
    manifest_headers.sort();
    assert_eq!(
        manifest_headers,
        vec![
            ("accept".to_string(), "application/json".to_string()),
            ("host".to_string(), server.address.to_string()),
            ("user-agent".to_string(), "Ligpit".to_string()),
        ]
    );
    assert!(manifest_request.raw.ends_with("\r\n\r\n"));
    assert_eq!(manifest_request.raw.matches("\r\n").count(), 5);
    assert!(!manifest_request.raw.contains("?"));

    // Download request: first fetch the manifest with a validly shaped local
    // release, then fail after the response so only the request bytes matter.
    let endpoint2 = server.url("/latest.json");
    let app2 = app_with_updater("dummy", &endpoint2);
    let opts2 = options("dummy", &endpoint2, &policy, &exe);
    let raw: Value = serde_json::from_str(&manifest(
        "9.9.9",
        &server.url("/package.bin"),
        "not-even-a-signature",
        "Sample notes.",
    ))
    .expect("manifest");
    let result = tauri::async_runtime::block_on(updates::download_release(
        app2.handle(),
        &opts2,
        &raw,
        "2026-12-25",
        Arc::new(AtomicBool::new(false)),
        |_, _| {},
    ));
    assert!(matches!(result, Err(updates::UpdateError::BadFile(_))));
    let download = server
        .requests()
        .into_iter()
        .find(|request| request.path == "/package.bin")
        .expect("package request reached the loopback listener");
    assert_eq!(download.method, "GET");
    assert_eq!(download.path, "/package.bin");
    let mut download_headers = download.headers.clone();
    download_headers.sort();
    assert_eq!(
        download_headers,
        vec![
            ("accept".to_string(), "application/octet-stream".to_string()),
            ("host".to_string(), server.address.to_string()),
            ("user-agent".to_string(), "Ligpit".to_string()),
        ]
    );
    assert!(download.raw.ends_with("\r\n\r\n"));
    assert_eq!(download.raw.matches("\r\n").count(), 5);
    // No local path, user name, paper word or code is in either request.
    for request in [manifest_request, &download] {
        for needle in [
            "/Users/",
            temp.path().to_string_lossy().as_ref(),
            "app-data",
            "INVENTED-PAPER-WORD-Q83",
            "000201",
        ] {
            assert!(
                !request.raw.contains(needle),
                "found {needle} in request: {}",
                request.raw
            );
        }
    }
}

#[test]
fn cached_malformed_absurd_older_and_equal_versions_are_dropped_and_cleaned() {
    let temp = temp_dir("q83-versions");
    let policy = UpdatePolicy::default();
    let page = tauri::test::mock_context(tauri::test::noop_assets());
    let app = tauri::test::mock_builder().build(page).expect("mock app");
    let current = app.package_info().version.to_string();
    let candidates = [
        ("older", "0.0.1".to_string()),
        ("equal", current.clone()),
        ("malformed", "not-a-version".to_string()),
        (
            "absurd",
            "9999999999999999999999999999999999999999.0.0".to_string(),
        ),
        ("four parts", format!("{current}.1")),
        ("leading zero", "01.2.3".to_string()),
        ("v prefix", "v9.9.9".to_string()),
    ];
    for (label, version) in candidates {
        let app_data = temp.path().join(format!("app-data-{label}"));
        let release = FoundRelease {
            version: version.clone(),
            date: "2026-12-25".to_string(),
            notes: "Invented notes.".to_string(),
            raw_json: json!({
                "version": version,
                "platforms": { target(): { "url": "https://github.com/daydreamingprince/ligpit/releases/download/v9/pkg", "signature": "x" } }
            }),
        };
        updates::save_cached(&app_data, &release, b"invented bytes", &policy).expect("seed cache");
        let snapshot = updates::snapshot(
            app.handle(),
            &app_data,
            Some("dummy"),
            "2026-12-25",
            Some(&temp.path().join("app-bundle")),
        );
        assert!(
            snapshot.cached.is_none(),
            "{label} version {version:?} must not be offered as an update"
        );
        assert!(
            !updates::pending_meta_path(&app_data).exists(),
            "{label} meta left behind"
        );
        assert!(
            !updates::pending_pkg_path(&app_data).exists(),
            "{label} package left behind"
        );
    }

    // A damaged metadata file is removed with its package, not left in the update cache.
    let app_data = temp.path().join("app-data-damaged");
    fs::create_dir_all(updates::updates_dir(&app_data)).expect("updates dir");
    fs::write(updates::pending_meta_path(&app_data), b"{damaged").expect("damaged meta");
    fs::write(updates::pending_pkg_path(&app_data), b"invented bytes").expect("package");
    assert!(updates::load_cached_meta(&app_data, &policy).is_none());
    assert!(!updates::pending_meta_path(&app_data).exists());
    assert!(!updates::pending_pkg_path(&app_data).exists());

    // A half-saved pair and temporary part files from a kill are cleaned too.
    let app_data = temp.path().join("app-data-kill");
    let dir = updates::updates_dir(&app_data);
    fs::create_dir_all(&dir).expect("updates dir");
    fs::write(dir.join(".pending.pkg.part-123-0000000000000001"), b"half").expect("pkg part");
    fs::write(dir.join(".pending.json.part-123-0000000000000002"), b"half").expect("meta part");
    fs::write(updates::pending_meta_path(&app_data), b"only meta").expect("orphan meta");
    updates::cleanup_partial_saves(&app_data);
    let left = fs::read_dir(&dir)
        .expect("read updates dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(left.is_empty(), "kill leftovers remained: {left:?}");
}

#[test]
fn remote_manifest_with_older_equal_malformed_or_absurd_version_is_refused() {
    let temp = temp_dir("q83-remote-versions");
    let policy = UpdatePolicy::default();
    let exe = temp.path().join("app-bundle");
    let page = tauri::test::mock_context(tauri::test::noop_assets());
    let bare = tauri::test::mock_builder().build(page).expect("mock app");
    let current = bare.package_info().version.to_string();
    let cases = [
        ("older", "0.0.1".to_string(), "newest"),
        ("equal", current.clone(), "newest"),
        ("malformed", "not-a-version".to_string(), "failed"),
        (
            "absurd",
            "9999999999999999999999999999999999999999.0.0".to_string(),
            "failed",
        ),
        ("four parts", format!("{current}.1"), "failed"),
    ];
    for (label, version, expected) in cases {
        let body = manifest(
            &version,
            "https://github.com/daydreamingprince/ligpit/releases/download/v1/pkg",
            "not-even-a-signature",
            "Sample notes.",
        );
        let server = RawServer::new(move |_| {
            (
                200,
                b"Content-Type: application/json\r\n".to_vec(),
                body.clone().into_bytes(),
            )
        });
        let app_data = temp
            .path()
            .join(format!("app-data-{}", label.replace(' ', "-")));
        let endpoint = server.url("/latest.json");
        let app = app_with_updater("dummy", &endpoint);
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
        assert_eq!(reply.result, expected, "{label} version {version:?}");
        assert!(reply.release.is_none(), "{label} offered a release");
        assert_eq!(server.requests().len(), 1, "{label} made extra requests");
        assert!(
            !updates::pending_meta_path(&app_data).exists(),
            "{label} left meta"
        );
        assert!(
            !updates::pending_pkg_path(&app_data).exists(),
            "{label} left package"
        );
    }
}

#[test]
fn manifest_download_address_must_be_https_this_repo_standard_port_and_no_user_name() {
    let temp = temp_dir("q83-manifest-address");
    let exe = temp.path().join("app-bundle");
    let cases = [
        (
            "plain http",
            "http://github.com/daydreamingprince/ligpit/releases/download/v1/pkg",
        ),
        (
            "other site",
            "https://example.invalid/daydreamingprince/ligpit/releases/download/v1/pkg",
        ),
        (
            "other port",
            "https://github.com:444/daydreamingprince/ligpit/releases/download/v1/pkg",
        ),
        (
            "user name",
            "https://someone@github.com/daydreamingprince/ligpit/releases/download/v1/pkg",
        ),
        (
            "other repo",
            "https://github.com/daydreamingprince/other/releases/download/v1/pkg",
        ),
        (
            "query",
            "https://github.com/daydreamingprince/ligpit/releases/download/v1/pkg?token=x",
        ),
        (
            "fragment",
            "https://github.com/daydreamingprince/ligpit/releases/download/v1/pkg#part",
        ),
        (
            "dot dot",
            "https://github.com/daydreamingprince/ligpit/releases/download/../pkg",
        ),
    ];
    let policy = UpdatePolicy::default();
    for (label, bad_url) in cases {
        let body = manifest("9.9.9", bad_url, "not-even-a-signature", "Sample notes.");
        let server = RawServer::new(move |_| {
            (
                200,
                b"Content-Type: application/json\r\n".to_vec(),
                body.clone().into_bytes(),
            )
        });
        let app_data = temp
            .path()
            .join(format!("app-data-{}", label.replace(' ', "-")));
        let endpoint = server.url("/latest.json");
        let app = app_with_updater("dummy", &endpoint);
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
        assert_eq!(
            reply.result, "failed",
            "{label} was accepted: {}",
            reply.result
        );
        assert!(reply.release.is_none(), "{label} offered a release");
        assert_eq!(
            server.requests().len(),
            1,
            "{label} made more than the manifest request"
        );
    }

    // The ordinary release download address with the standard port is still allowed.
    let ok_body = manifest(
        "9.9.9",
        "https://github.com/daydreamingprince/ligpit/releases/download/v1/pkg",
        "not-even-a-signature",
        "Sample notes.",
    );
    let server = RawServer::new(move |_| {
        (
            200,
            b"Content-Type: application/json\r\n".to_vec(),
            ok_body.clone().into_bytes(),
        )
    });
    let app_data = temp.path().join("app-data-good");
    let endpoint = server.url("/latest.json");
    let app = app_with_updater("dummy", &endpoint);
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
}

#[test]
fn failed_daily_look_is_never_retried_in_a_tight_loop_same_day() {
    let temp = temp_dir("q83-failed-daily");
    let app_data = temp.path().join("app-data");
    let exe = temp.path().join("app-bundle");
    let server = RawServer::new(|_| (500, Vec::new(), b"not available".to_vec()));
    let endpoint = server.url("/latest.json");
    let app = app_with_updater("dummy", &endpoint);
    let policy = UpdatePolicy::default();
    let opts = options("dummy", &endpoint, &policy, &exe);
    settings::write_settings(
        &app_data,
        &settings::Settings {
            updates_asked: true,
            updates_checking: true,
            ..Default::default()
        },
    )
    .expect("settings");
    let check = |day: &str| {
        tauri::async_runtime::block_on(updates::run_check(
            app.handle(),
            &app_data,
            CheckReason::Daily,
            Some("dummy"),
            day,
            "2026-12-25T09:00:00+08:00",
            &opts,
        ))
    };
    assert_eq!(check("2026-12-25").result, "failed");
    assert_eq!(server.requests().len(), 1);
    for _ in 0..25 {
        let reply = check("2026-12-25");
        assert_eq!(reply.result, "skipped");
    }
    assert_eq!(
        server.requests().len(),
        1,
        "same-day failures must not retry"
    );
    // Restarting is another snapshot and another daily call; still no request.
    let snap = updates::snapshot(
        app.handle(),
        &app_data,
        Some("dummy"),
        "2026-12-25",
        Some(&exe),
    );
    assert_eq!(snap.last_attempt_day.as_deref(), Some("2026-12-25"));
    assert_eq!(check("2026-12-25").result, "skipped");
    assert_eq!(server.requests().len(), 1);
    // The next local day gets one new try, then stops again.
    assert_eq!(check("2026-12-26").result, "failed");
    assert_eq!(server.requests().len(), 2);
    for _ in 0..10 {
        assert_eq!(check("2026-12-26").result, "skipped");
    }
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn notes_length_is_bounded_and_update_cache_keeps_no_local_words_or_paths() {
    let temp = temp_dir("q83-cache-privacy");
    let exe = temp.path().join("app-bundle");
    let policy = UpdatePolicy::default();
    let long = "INVENTED-LONG-NOTE-".repeat(1200);
    assert!(long.len() > updates::MAX_NOTES_BYTES);
    let body = manifest(
        "9.9.9",
        "http://127.0.0.1:9/pkg",
        "not-even-a-signature",
        &long,
    );
    let server = RawServer::new(move |_| {
        (
            200,
            b"Content-Type: application/json\r\n".to_vec(),
            body.clone().into_bytes(),
        )
    });
    let app_data = temp.path().join("app-data-long");
    let endpoint = server.url("/latest.json");
    let app = app_with_updater("dummy", &endpoint);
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
    assert!(reply.release.is_none());
    assert!(!updates::pending_meta_path(&app_data).exists());
    assert!(!updates::pending_pkg_path(&app_data).exists());

    // A valid manifest is cached without any Vault path, read word or QR code.
    let secret_path = "/tmp/invented-private-vault-q83";
    settings::write_settings(
        &app_data,
        &settings::Settings {
            vault_path: Some(PathBuf::from(secret_path)),
            updates_asked: true,
            updates_checking: true,
            ..Default::default()
        },
    )
    .expect("settings");
    let release = FoundRelease {
        version: "9.9.9".to_string(),
        date: "2026-12-25".to_string(),
        notes: "Plain invented notes.".to_string(),
        raw_json: json!({
            "version": "9.9.9",
            "notes": "Plain invented notes.",
            "platforms": { target(): { "url": "https://github.com/daydreamingprince/ligpit/releases/download/v9/pkg", "signature": "x" } }
        }),
    };
    updates::save_cached(&app_data, &release, b"invented package bytes", &policy).expect("cache");
    for path in [
        updates::pending_meta_path(&app_data),
        updates::pending_pkg_path(&app_data),
    ] {
        let text = String::from_utf8_lossy(&fs::read(&path).expect("read cache file")).into_owned();
        for needle in [
            secret_path,
            "INVENTED-PAPER-WORD-Q83",
            "INVENTED-ACCOUNT-0002",
            "INVENTED-WIFI-PASSWORD",
            "000201",
        ] {
            assert!(
                !text.contains(needle),
                "{needle} leaked into {}",
                path.display()
            );
        }
    }
}

#[test]
fn production_csp_capabilities_and_page_commands_allow_no_outside_connection_or_fetch() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config: Value = serde_json::from_str(
        &fs::read_to_string(manifest_dir.join("tauri.conf.json")).expect("tauri.conf.json"),
    )
    .expect("valid config json");
    let security = &config["app"]["security"];
    let csp = security["csp"].as_str().expect("production csp");
    assert_eq!(
        csp,
        "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; connect-src ipc: http://ipc.localhost; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    for directive in [
        "default-src 'none'",
        "script-src 'self'",
        "style-src 'self'",
        "font-src 'self'",
        "connect-src ipc: http://ipc.localhost",
        "base-uri 'none'",
        "form-action 'none'",
        "frame-ancestors 'none'",
    ] {
        assert!(
            csp.split("; ").any(|part| part == directive),
            "missing {directive}"
        );
    }
    assert!(!csp.contains("img-src") && !csp.contains("frame-src") && !csp.contains("object-src"));
    assert!(
        !csp.contains("https://") && !csp.contains("http://")
            || csp.contains("http://ipc.localhost")
    );
    assert_eq!(
        csp.matches("http://").count(),
        1,
        "only the local ipc origin is allowed"
    );
    let dev_csp = security["devCsp"].as_str().expect("dev csp");
    assert!(dev_csp.contains("http://ipc.localhost"));
    assert!(dev_csp.contains("ws://localhost:1420") && dev_csp.contains("ws://127.0.0.1:1420"));
    assert!(!dev_csp.contains("https://"));

    let capabilities_dir = manifest_dir.join("capabilities");
    let mut capability_files = Vec::new();
    for entry in fs::read_dir(&capabilities_dir).expect("capabilities dir") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
            capability_files.push(path);
        }
    }
    assert_eq!(
        capability_files.len(),
        1,
        "only the default capability file ships"
    );
    let capability: Value =
        serde_json::from_str(&fs::read_to_string(&capability_files[0]).expect("capability json"))
            .expect("valid capability json");
    assert_eq!(capability["windows"], json!(["main"]));
    let mut permissions = capability["permissions"]
        .as_array()
        .expect("permissions array")
        .iter()
        .map(|value| value.as_str().expect("permission string").to_string())
        .collect::<Vec<_>>();
    permissions.sort();
    assert_eq!(
        permissions,
        vec![
            "core:event:allow-listen".to_string(),
            "core:event:allow-unlisten".to_string(),
            "core:path:allow-join".to_string(),
            "core:path:allow-resolve-directory".to_string(),
            "dialog:allow-open".to_string(),
        ]
    );
    for permission in &permissions {
        assert!(
            !permission.contains("opener"),
            "grown opener permission: {permission}"
        );
        assert!(
            !permission.contains("http"),
            "network permission: {permission}"
        );
        assert!(
            !permission.contains("shell"),
            "shell permission: {permission}"
        );
        assert!(
            !permission.contains("updater"),
            "updater permission: {permission}"
        );
    }

    let ipc = fs::read_to_string(manifest_dir.join("../src/lib/ipc.ts")).expect("ipc.ts");
    for line in ipc.lines().filter(|line| {
        line.trim_start().starts_with("invoke<")
            || line.trim_start().starts_with("export const") && line.contains("invoke<")
    }) {
        if line.contains("update_")
            || line.contains("'open_link'")
            || line.contains("'qr_open_link'")
        {
            assert!(
                !line.contains("url") && !line.contains("endpoint") && !line.contains("address"),
                "page passes an address: {line}"
            );
        }
    }
    for command in [
        "update_state",
        "update_answer",
        "update_set_checking",
        "update_mark_asked",
        "update_check_daily",
        "update_check_now",
        "update_download",
        "update_stop",
        "update_choose_next_open",
        "update_clear_next_open",
        "update_install",
        "update_install_next_open",
        "update_ack_installed",
        "update_open_download_page",
    ] {
        assert!(
            ipc.contains(&format!("'{command}'")),
            "missing command {command}"
        );
    }
    assert!(ipc.contains("invoke<void>('open_link', { link })"));
    assert!(ipc.contains("invoke<void>('qr_open_link', { sha256, code })"));

    // Front-end source other than the development fake and tests never calls
    // fetch, XMLHttpRequest, WebSocket, EventSource or sendBeacon.
    fn visit(dir: &Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(dir).expect("read src") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                if path.file_name().and_then(|name| name.to_str()) == Some("dev") {
                    continue;
                }
                visit(&path, found);
                continue;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if !matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("ts" | "tsx" | "js" | "jsx")
            ) || name.contains(".test.")
            {
                continue;
            }
            let text = fs::read_to_string(&path).expect("source file");
            for api in [
                "fetch(",
                "XMLHttpRequest",
                "WebSocket",
                "EventSource",
                "sendBeacon",
            ] {
                if text.contains(api) {
                    found.push(format!("{api} in {}", path.display()));
                }
            }
        }
    }
    let mut found = Vec::new();
    visit(&manifest_dir.join("../src"), &mut found);
    assert!(found.is_empty(), "front-end network APIs found: {found:?}");
}

/// The phone page's two sending scripts live outside src/, so the rule above does not see them.
/// They run on the phone and may only call back to the computer that served them.
#[test]
fn phone_snap_scripts_send_only_the_listed_calls_to_their_own_origin() {
    fn words(text: &str, word: &str) -> usize {
        text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$')
            .filter(|part| *part == word)
            .count()
    }

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/snap/page");
    let mut names = fs::read_dir(&dir)
        .expect("page dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("name")
        })
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(
        names,
        ["seal.js", "send.js"],
        "a new file needs its own rule"
    );

    let seal = fs::read_to_string(dir.join("seal.js")).expect("seal.js");
    let send = fs::read_to_string(dir.join("send.js")).expect("send.js");
    for (name, text) in [("seal.js", &seal), ("send.js", &send)] {
        for api in [
            "fetch",
            "WebSocket",
            "WebSocketStream",
            "WebTransport",
            "EventSource",
            "sendBeacon",
            "RTCPeerConnection",
            "Worker",
            "SharedWorker",
            "serviceWorker",
            "importScripts",
            "import",
            "BroadcastChannel",
            "MessageChannel",
            "postMessage",
            "RTCDataChannel",
            "navigator",
            "Image",
            "Audio",
            "src",
            "href",
            "action",
            "submit",
            "innerHTML",
            "eval",
            "Function",
        ] {
            assert_eq!(words(text, api), 0, "{api} in {name}");
        }
        for piece in [
            "://",
            "window.open",
            "location =",
            "location.replace",
            "location.assign",
        ] {
            assert!(!text.contains(piece), "{piece} in {name}");
        }
    }

    assert_eq!(words(&seal, "XMLHttpRequest"), 0, "seal.js sends nothing");
    assert_eq!(words(&seal, "ask"), 0, "seal.js sends nothing");

    // One way out: the ask() helper, which opens the path it is given and nothing else.
    assert_eq!(words(&send, "XMLHttpRequest"), 1);
    assert_eq!(send.matches("request.open(method, path);").count(), 1);
    assert_eq!(send.matches(".open(method").count(), 1);
    assert_eq!(send.matches(".send(").count(), 1);
    assert_eq!(words(&send, "path"), 2, "the path is passed on unchanged");

    let calls = [
        "function ask(method, path,",
        "ask('GET', '/api/hello')",
        "ask('POST', '/api/hello',",
        "ask('POST', '/api/piece',",
        "ask('POST', '/api/done',",
    ];
    assert_eq!(words(&send, "ask"), calls.len(), "ask() has other uses");
    for call in calls {
        assert_eq!(send.matches(call).count(), 1, "missing or repeated: {call}");
    }

    // The phone may keep only its own number and the computer's number for this code.
    // The secret and derived keys stay in memory.
    assert_eq!(send.matches("'ligpit-phone'").count(), 2);
    assert_eq!(
        send.matches("keptCode = { s: hex(s), c: hex(c) };").count(),
        1
    );
    for line in send
        .lines()
        .filter(|line| line.contains("localStorage") || line.contains("keptCode"))
    {
        for hidden in ["secret", "ikm", "request", "answer"] {
            assert_eq!(words(line, hidden), 0, "{hidden} kept on the phone: {line}");
        }
    }
}
