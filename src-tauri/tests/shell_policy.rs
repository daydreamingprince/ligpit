use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn manifest_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn collect_capability_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("capabilities directory should exist") {
        let path = entry.expect("capability entry should be readable").path();
        if path.is_dir() {
            collect_capability_files(&path, files);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
            files.push(path);
        }
    }
}

fn is_opener_path_permission(permission: &str) -> bool {
    permission == "opener:default"
        || (permission.starts_with("opener:")
            && !permission.starts_with("opener:deny-")
            && (permission.contains("open-path") || permission.contains("reveal-item-in-dir")))
}

fn check_capability_value(file: &Path, value: &Value) {
    match value {
        Value::String(text) => {
            assert!(
                !is_opener_path_permission(text),
                "{} grants an opener path permission: {text}",
                file.display()
            );
            assert!(
                !text.contains("**"),
                "{} contains a ** scope: {text}",
                file.display()
            );
        }
        Value::Array(items) => {
            for item in items {
                check_capability_value(file, item);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                check_capability_value(file, item);
            }
        }
        _ => {}
    }
}

#[test]
fn default_capability_grants_only_the_window_permissions() {
    let raw = fs::read_to_string(manifest_path("capabilities/default.json"))
        .expect("default capability should be readable");
    let value: Value = serde_json::from_str(&raw).expect("default capability should be valid JSON");
    assert_eq!(value["identifier"], "default");
    assert_eq!(value["windows"], serde_json::json!(["main"]));
    let permissions: BTreeSet<String> = value["permissions"]
        .as_array()
        .expect("permissions should be an array")
        .iter()
        .map(|permission| {
            permission
                .as_str()
                .expect("each permission should be a single identifier")
                .to_string()
        })
        .collect();
    let expected: BTreeSet<String> = [
        "core:event:allow-listen",
        "core:event:allow-unlisten",
        "core:path:allow-join",
        "core:path:allow-resolve-directory",
        "dialog:allow-open",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    assert_eq!(
        permissions, expected,
        "default capability must grant exactly the permissions the window uses; update the test deliberately when the window gains a new permission"
    );
}

#[test]
fn capabilities_do_not_grant_opener_paths_or_wildcard_scopes() {
    let dir = manifest_path("capabilities");
    let mut files = Vec::new();
    collect_capability_files(&dir, &mut files);
    files.sort();
    assert!(!files.is_empty(), "expected at least one capability file");

    for file in files {
        let raw = fs::read_to_string(&file).expect("capability file should be readable");
        let value: Value = serde_json::from_str(&raw)
            .unwrap_or_else(|error| panic!("{} is not valid JSON: {error}", file.display()));
        check_capability_value(&file, &value);
    }
}

fn parse_csp(value: &Value) -> BTreeMap<String, Vec<String>> {
    match value {
        Value::String(policy) => {
            let mut directives = BTreeMap::new();
            for directive in policy.split(';') {
                let mut parts = directive.split_whitespace();
                let Some(name) = parts.next() else {
                    continue;
                };
                directives.insert(
                    name.to_ascii_lowercase(),
                    parts.map(str::to_owned).collect(),
                );
            }
            directives
        }
        Value::Object(map) => map
            .iter()
            .map(|(name, sources)| {
                let sources = match sources {
                    Value::String(list) => list.split_whitespace().map(str::to_owned).collect(),
                    Value::Array(list) => list
                        .iter()
                        .map(|source| {
                            source
                                .as_str()
                                .expect("CSP directive sources should be strings")
                                .to_owned()
                        })
                        .collect(),
                    _ => panic!("unexpected CSP directive value for {name}"),
                };
                (name.to_ascii_lowercase(), sources)
            })
            .collect(),
        _ => panic!("CSP should be a policy string or a directive map"),
    }
}

fn is_remote_source(source: &str) -> bool {
    let source = source.trim();
    if source == "*" {
        return true;
    }
    if source.starts_with('\'') && source.ends_with('\'') {
        return false;
    }
    if let Some((scheme, rest)) = source.split_once("://") {
        if !matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http" | "https" | "ws" | "wss"
        ) {
            return false;
        }
        let host = rest.split(['/', ':', '?', '#']).next().unwrap_or_default();
        return !matches!(host, "localhost" | "127.0.0.1" | "ipc.localhost");
    }
    if let Some(rest) = source.strip_prefix("//") {
        let host = rest.split(['/', ':', '?', '#']).next().unwrap_or_default();
        return !matches!(host, "localhost" | "127.0.0.1");
    }
    if let Some(scheme) = source.strip_suffix(':') {
        let scheme = scheme.to_ascii_lowercase();
        if matches!(scheme.as_str(), "http" | "https" | "ws" | "wss") {
            return true;
        }
        if !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            return false;
        }
    }
    true
}

#[test]
fn remote_source_classification_covers_bare_schemes_and_wildcard() {
    for source in [
        "http:",
        "https:",
        "ws:",
        "wss:",
        "HTTPS:",
        "*",
        "https://example.com",
        "http://example.com",
        "ws://example.com/socket",
        "wss://example.com/socket",
        "//example.com/file",
    ] {
        assert!(
            is_remote_source(source),
            "{source} should be classified as remote"
        );
    }

    for source in [
        "ipc:",
        "ipc://localhost",
        "http://ipc.localhost",
        "http://localhost:1420",
        "ws://127.0.0.1:1420",
        "'self'",
        "'none'",
        "data:",
    ] {
        assert!(
            !is_remote_source(source),
            "{source} should be classified as local"
        );
    }
}

#[test]
fn production_csp_is_present_and_offline() {
    let raw = fs::read_to_string(manifest_path("tauri.conf.json"))
        .expect("tauri.conf.json should be readable");
    let config: Value = serde_json::from_str(&raw).expect("tauri.conf.json should be valid JSON");
    let csp = config
        .pointer("/app/security/csp")
        .expect("production CSP is missing");
    assert!(!csp.is_null(), "production CSP is missing");

    let directives = parse_csp(csp);
    assert!(!directives.is_empty(), "production CSP is empty");
    for (directive, sources) in &directives {
        for source in sources {
            assert!(
                !is_remote_source(source),
                "production CSP directive {directive} allows remote source {source}"
            );
        }
    }

    let script_sources = directives
        .get("script-src")
        .expect("production CSP should define script-src");
    assert!(
        !script_sources
            .iter()
            .any(|source| source == "'unsafe-inline'" || source == "'unsafe-eval'"),
        "production CSP script-src must not allow unsafe inline or eval"
    );
}
