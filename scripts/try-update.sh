#!/usr/bin/env bash
# Manual two-app updater trial for macOS. It builds nothing: it only copies,
# archives, signs and serves two apps you already built as trial apps (see
# docs/RELEASING.md) and a throw-away signing key. The newer app is served
# from 127.0.0.1; the older app is copied to a temporary folder with its own
# HOME, app data and Vault, and launched with the trial endpoint and public
# key. /Applications/Ligpit.app, the owner's settings and the real Ligpit
# folder are never used.
set -euo pipefail

usage() {
  cat >&2 <<'USAGE'
usage: scripts/try-update.sh [--checking-on] <older.app> <newer.app> <throwaway-private-key> [password]

  --checking-on         start with checking for new versions switched on
  older.app, newer.app  trial-built Ligpit.app bundles (identifier app.ligpit.desktop.trial)
  throwaway-private-key  tauri signer private key (its .pub file must sit beside it)
  password               key password, or set TAURI_SIGNING_PRIVATE_KEY_PASSWORD

The app runs from a temporary folder under its own HOME and TMPDIR. Close Ligpit
when the trial is over; the temporary folder and local server are removed on exit.
USAGE
}

die() {
  printf 'try-update: %s\n' "$*" >&2
  exit 1
}

CHECKING_ON=0
POSITIONAL=()
for arg in "$@"; do
  case "$arg" in
    -h|--help)
      usage
      exit 0
      ;;
    --checking-on)
      CHECKING_ON=1
      ;;
    --)
      ;;
    -* )
      usage
      die "unknown option: $arg"
      ;;
    *)
      POSITIONAL+=("$arg")
      ;;
  esac
done

if [ "$(uname -s)" != "Darwin" ]; then
  die "this trial runs on macOS only"
fi
if [ "${#POSITIONAL[@]}" -lt 3 ] || [ "${#POSITIONAL[@]}" -gt 4 ]; then
  usage
  exit 2
fi

OLD_APP=${POSITIONAL[0]}
NEW_APP=${POSITIONAL[1]}
KEY_FILE=${POSITIONAL[2]}
PASSWORD=${POSITIONAL[3]:-${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}}
if [ -z "$PASSWORD" ]; then
  die "give the throwaway key password as the 4th argument or in TAURI_SIGNING_PRIVATE_KEY_PASSWORD"
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TAURI_CLI="$ROOT/node_modules/@tauri-apps/cli/tauri.js"
[ -f "$TAURI_CLI" ] || die "npm dependencies are missing; run npm ci first"

canon() {
  (cd "$1" && pwd -P)
}

[ -d "$OLD_APP" ] || die "the older app is not a folder: $OLD_APP"
[ -d "$NEW_APP" ] || die "the newer app is not a folder: $NEW_APP"
OLD_REAL=$(canon "$OLD_APP")
NEW_REAL=$(canon "$NEW_APP")
if [ "$OLD_REAL" = "/Applications/Ligpit.app" ] || [ "$NEW_REAL" = "/Applications/Ligpit.app" ]; then
  die "refusing /Applications/Ligpit.app; pass built copies, never the installed app"
fi
[ -f "$KEY_FILE" ] || die "the throwaway private key is not a file: $KEY_FILE"
[ -f "${KEY_FILE}.pub" ] || die "the throwaway public key ${KEY_FILE}.pub is missing; tauri signer generate writes it beside the key"

plist_value() {
  /usr/libexec/PlistBuddy -c "Print :$2" "$1/Contents/Info.plist" 2>/dev/null
}

check_trial_app() {
  local app=$1 label=$2
  local plist="$app/Contents/Info.plist"
  [ -f "$plist" ] || die "$label has no Contents/Info.plist: $app"
  local identifier executable
  identifier=$(plist_value "$app" CFBundleIdentifier || true)
  if [ "$identifier" != "app.ligpit.desktop.trial" ]; then
    die "$label is not a trial build (identifier is '${identifier:-missing}', expected app.ligpit.desktop.trial). Use copies built as trial apps."
  fi
  executable=$(plist_value "$app" CFBundleExecutable || true)
  [ -n "$executable" ] || die "$label has no CFBundleExecutable"
  [ -x "$app/Contents/MacOS/$executable" ] || die "$label has no executable at Contents/MacOS/$executable"
  if ! LC_ALL=C grep -aq "LIGPIT_UPDATE_TRIAL_BUILD" "$app/Contents/MacOS/$executable"; then
    die "$label was not built as a trial app, so it cannot use the local trial address. Use copies built with the trial feature and trial settings."
  fi
}

check_trial_app "$OLD_APP" "the older app"
check_trial_app "$NEW_APP" "the newer app"

OLD_VERSION=$(plist_value "$OLD_APP" CFBundleShortVersionString || true)
NEW_VERSION=$(plist_value "$NEW_APP" CFBundleShortVersionString || true)
[ -n "$OLD_VERSION" ] || die "the older app has no CFBundleShortVersionString"
[ -n "$NEW_VERSION" ] || die "the newer app has no CFBundleShortVersionString"
node -e '
  const parse = (v) => {
    if (!/^[0-9]+\.[0-9]+\.[0-9]+$/.test(v)) process.exit(2);
    return v.split(".").map(Number);
  };
  const oldV = parse(process.argv[1]);
  const newV = parse(process.argv[2]);
  for (let i = 0; i < 3; i += 1) {
    if (newV[i] !== oldV[i]) process.exit(newV[i] > oldV[i] ? 0 : 1);
  }
  process.exit(1);
' -- "$OLD_VERSION" "$NEW_VERSION" || die "the newer app version ($NEW_VERSION) must be newer than the older app version ($OLD_VERSION)"

umask 077
WORK="$(mktemp -d /tmp/ligpit-try-update.XXXXXX)"
WORK="$(cd "$WORK" && pwd -P)"
case "$WORK" in
  /|""|"$HOME") die "refusing unsafe temporary folder '$WORK'" ;;
esac
TRIAL_HOME="$WORK/home"
TRIAL_TMP="$WORK/tmp"
TRIAL_VAULT="$WORK/Vault"
TRIAL_APP="$WORK/trial/Ligpit.app"
NEW_DIR="$WORK/new"
WWW="$WORK/www"
SOCKET_PATH="$TRIAL_TMP/ligpit-$(id -u)-si.sock"
if [ "$(printf '%s' "$SOCKET_PATH" | wc -c | tr -d ' ')" -gt 103 ]; then
  die "the trial's temporary folder gives a window socket path longer than 103 bytes: $SOCKET_PATH"
fi
APP_DATA="$TRIAL_HOME/Library/Application Support/app.ligpit.desktop.trial"
SETTINGS="$APP_DATA/settings.json"
server_pid=""
app_exe=""
app_pid=""

cleanup() {
  trap - EXIT INT TERM HUP
  if [ -n "$app_exe" ]; then
    pkill -f "$app_exe" >/dev/null 2>&1 || true
  fi
  if [ -n "$app_pid" ]; then
    kill "$app_pid" >/dev/null 2>&1 || true
    wait "$app_pid" >/dev/null 2>&1 || true
  fi
  if [ -n "$server_pid" ]; then
    kill "$server_pid" >/dev/null 2>&1 || true
    wait "$server_pid" >/dev/null 2>&1 || true
  fi
  if [ -d "$WORK" ]; then
    rm -rf "$WORK"
  fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

mkdir -p "$TRIAL_HOME" "$TRIAL_TMP" "$TRIAL_VAULT" "$APP_DATA" "$WWW" "$NEW_DIR" "$(dirname "$TRIAL_APP")"
ditto "$OLD_APP" "$TRIAL_APP"
xattr -cr "$TRIAL_APP" >/dev/null 2>&1 || true

NEW_NAME="$(basename "$NEW_APP")"
ditto "$NEW_APP" "$NEW_DIR/$NEW_NAME"
xattr -cr "$NEW_DIR/$NEW_NAME" >/dev/null 2>&1 || true
PACKAGE_NAME="Ligpit_${NEW_VERSION}_aarch64.app.tar.gz"
( cd "$NEW_DIR" && COPYFILE_DISABLE=1 tar -czf "$WWW/$PACKAGE_NAME" "$NEW_NAME" )
if ! HOME="$TRIAL_HOME" node "$TAURI_CLI" signer sign \
  --private-key-path "$KEY_FILE" \
  --password "$PASSWORD" \
  --app-version "$NEW_VERSION" \
  "$WWW/$PACKAGE_NAME" >/dev/null; then
  die "could not sign the trial package with the throwaway key"
fi
[ -s "$WWW/$PACKAGE_NAME.sig" ] || die "the signer did not write $PACKAGE_NAME.sig"
PUB_KEY="$(tr -d '\r\n' < "${KEY_FILE}.pub")"
[ -n "$PUB_KEY" ] || die "the throwaway public key is empty"

cat > "$WORK/server.cjs" <<'NODE'
const http = require('http');
const fs = require('fs');
const path = require('path');
const root = process.env.TRY_UPDATE_ROOT;
const portFile = process.env.TRY_UPDATE_PORT_FILE;
const server = http.createServer((req, res) => {
  if (req.method !== 'GET' && req.method !== 'HEAD') {
    res.writeHead(405);
    res.end();
    return;
  }
  let name;
  try {
    name = decodeURIComponent((req.url || '').split('?')[0].replace(/^\/+/, ''));
  } catch {
    res.writeHead(400);
    res.end();
    return;
  }
  if (!name || name.includes('/') || name.includes('\\') || name.includes('..')) {
    res.writeHead(404);
    res.end();
    return;
  }
  fs.readFile(path.join(root, name), (err, data) => {
    if (err) {
      res.writeHead(404);
      res.end();
      return;
    }
    res.writeHead(200, { 'Content-Length': data.length, 'Cache-Control': 'no-store' });
    if (req.method === 'HEAD') res.end();
    else res.end(data);
  });
});
server.listen(0, '127.0.0.1', () => {
  fs.writeFileSync(portFile, String(server.address().port));
});
process.on('SIGTERM', () => process.exit(0));
process.on('SIGINT', () => process.exit(0));
NODE
TRY_UPDATE_ROOT="$WWW" TRY_UPDATE_PORT_FILE="$WORK/port" node "$WORK/server.cjs" >/dev/null 2>&1 &
server_pid=$!
for _ in $(seq 1 100); do
  [ -s "$WORK/port" ] && break
  kill -0 "$server_pid" >/dev/null 2>&1 || die "the local trial server did not start"
  sleep 0.05
done
[ -s "$WORK/port" ] || die "the local trial server did not give a port"
PORT="$(cat "$WORK/port")"
case "$PORT" in
  ""|*[!0-9]*) die "the local trial server gave a bad port" ;;
esac
ENDPOINT="http://127.0.0.1:${PORT}/latest.json"
PACKAGE_URL="http://127.0.0.1:${PORT}/${PACKAGE_NAME}"
node -e '
  const fs = require("fs");
  const [version, url, signatureFile, out, notes, date] = process.argv.slice(1);
  const signature = fs.readFileSync(signatureFile, "utf8").trim();
  const manifest = {
    version,
    pub_date: date,
    notes,
    platforms: { "darwin-aarch64": { url, signature } },
  };
  fs.writeFileSync(out, JSON.stringify(manifest, null, 2) + "\n");
' -- "$NEW_VERSION" "$PACKAGE_URL" "$WWW/$PACKAGE_NAME.sig" "$WWW/latest.json" \
  "Trial update from the local Ligpit server. These notes are plain text." \
  "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
[ -s "$WWW/latest.json" ] || die "latest.json was not written"

node -e '
  const fs = require("fs");
  const [out, vault, checking] = process.argv.slice(1);
  fs.writeFileSync(out, JSON.stringify({ vault_path: vault, updates_asked: true, updates_checking: checking === "1" }, null, 2) + "\n");
' -- "$SETTINGS" "$TRIAL_VAULT" "$CHECKING_ON"
[ -s "$SETTINGS" ] || die "trial settings were not written"

app_exe="$TRIAL_APP/Contents/MacOS/$(plist_value "$TRIAL_APP" CFBundleExecutable)"
[ -x "$app_exe" ] || die "the trial copy has no executable"

printf 'try-update: newer Ligpit %s is served at %s\n' "$NEW_VERSION" "$ENDPOINT"
printf 'try-update: older Ligpit %s is running as a temporary trial copy with HOME=%s\n' "$OLD_VERSION" "$TRIAL_HOME"
if [ "$CHECKING_ON" = 1 ]; then
  printf 'try-update: checking for new versions is on; the slip should come by itself.\n'
else
  printf 'try-update: in Ligpit open About and press Check now, download, then restart. Close Ligpit when done.\n'
fi
( cd "$WORK" && exec env HOME="$TRIAL_HOME" TMPDIR="$TRIAL_TMP" LIGPIT_UPDATE_TRIAL_ENDPOINT="$ENDPOINT" LIGPIT_UPDATE_TRIAL_PUBLIC_KEY="$PUB_KEY" "$app_exe" ) &
app_pid=$!

while :; do
  if kill -0 "$app_pid" >/dev/null 2>&1 || pgrep -f "$app_exe" >/dev/null 2>&1; then
    sleep 0.5
    continue
  fi
  sleep 1
  if kill -0 "$app_pid" >/dev/null 2>&1 || pgrep -f "$app_exe" >/dev/null 2>&1; then
    continue
  fi
  break
done
wait "$app_pid" >/dev/null 2>&1 || true
app_pid=""
