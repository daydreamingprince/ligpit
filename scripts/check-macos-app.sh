#!/bin/sh
# Checks the signed macOS Ligpit.app before a release:
# the hardened runtime flag, the exact PDFium entitlement, and the packaged
# PDFium self-check. When SIP is enabled, it also proves that a copy signed
# without the entitlement fails; otherwise it prints that this Mac cannot
# prove the negative control and succeeds.
set -eu

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
APP="${1:-$ROOT/src-tauri/target/release/bundle/macos/Ligpit.app}"
APP="${APP%/}"
EXPECTED_ENTITLEMENTS='{"com.apple.security.cs.disable-library-validation":true}'

fail() {
  printf 'FAIL: %s\n' "$*" >&2
  exit 1
}

WORK="$(mktemp -d "${TMPDIR:-/tmp}/ligpit-mac-check.XXXXXX")"
cleanup() {
  rm -rf "$WORK"
}
trap cleanup EXIT HUP INT TERM
mkdir -p "$WORK/home"

sw_vers
SIP_OUTPUT="$(csrutil status 2>&1 || true)"
printf '%s\n' "$SIP_OUTPUT"

[ -d "$APP" ] || fail "app bundle not found at $APP"

if ! VERIFY_OUTPUT="$(codesign --verify --deep --strict --verbose=2 "$APP" 2>&1)"; then
  printf '%s\n' "$VERIFY_OUTPUT" >&2
  fail "the app is not correctly signed (codesign --verify --deep --strict failed for $APP)"
fi

SIGN_INFO="$(codesign -dvvv "$APP" 2>&1 || true)"
FLAGS_LINE="$(printf '%s\n' "$SIGN_INFO" | grep '^CodeDirectory ' | head -n 1 || true)"
if ! printf '%s\n' "$FLAGS_LINE" | grep -Eq 'flags=0x[0-9a-fA-F]+\([^)]*runtime[^)]*\)'; then
  fail "the signed app is missing the hardened runtime flag (expected ...runtime... in: ${FLAGS_LINE:-no CodeDirectory line})"
fi

ENTITLEMENTS="$WORK/entitlements.plist"
codesign -d --entitlements :- "$APP" >"$ENTITLEMENTS" 2>/dev/null || true
if [ ! -s "$ENTITLEMENTS" ]; then
  fail "the signed app has no entitlements; missing com.apple.security.cs.disable-library-validation = true"
fi
if ! ENTITLEMENTS_JSON_RAW="$(plutil -convert json -o - "$ENTITLEMENTS" 2>/dev/null)"; then
  fail "the signed app entitlements are not a readable property list; expected only com.apple.security.cs.disable-library-validation = true"
fi
ENTITLEMENTS_JSON="$(printf '%s' "$ENTITLEMENTS_JSON_RAW" | tr -d '[:space:]')"
if [ "$ENTITLEMENTS_JSON" != "$EXPECTED_ENTITLEMENTS" ]; then
  case "$ENTITLEMENTS_JSON" in
    *'"com.apple.security.cs.disable-library-validation"'*)
      if printf '%s' "$ENTITLEMENTS_JSON" | grep -q '"com.apple.security.cs.disable-library-validation":true'; then
        fail "the signed app has extra entitlements; expected only com.apple.security.cs.disable-library-validation = true (found: $ENTITLEMENTS_JSON)"
      fi
      fail "the signed app entitlement com.apple.security.cs.disable-library-validation is not true (found: $ENTITLEMENTS_JSON)"
      ;;
    *)
      fail "the signed app is missing com.apple.security.cs.disable-library-validation = true (found: $ENTITLEMENTS_JSON)"
      ;;
  esac
fi
cmp -s "$ROOT/LICENSE" "$APP/Contents/Resources/licenses/LICENSE" ||
  fail "the app is missing Ligpit's license at Contents/Resources/licenses/LICENSE"
node "$ROOT/scripts/check-bundle-licenses.mjs" "$APP/Contents/Resources/licenses" ||
  fail "the app's license and notice files do not match the source"

printf 'Static checks passed: hardened runtime flag and exactly com.apple.security.cs.disable-library-validation = true\n'

STAGE="$WORK/stage"
mkdir -p "$STAGE"
ditto "$APP" "$STAGE/Ligpit.app"
EXE="$STAGE/Ligpit.app/Contents/MacOS/ligpit"
[ -x "$EXE" ] || fail "the app bundle is missing its executable at Contents/MacOS/ligpit"

OUT="$WORK/check.out"
ERR="$WORK/check.err"
if ! env HOME="$WORK/home" "$EXE" --ligpit-pdf-self-check >"$OUT" 2>"$ERR"; then
  cat "$ERR" >&2
  fail "the packaged PDFium check failed for $APP"
fi
if ! grep -q '^PDF check passed:' "$OUT"; then
  cat "$OUT" >&2
  fail "the packaged PDFium check did not print a 'PDF check passed:' line"
fi
if [ "$(wc -l < "$OUT" | tr -d ' ')" -ne 1 ]; then
  cat "$OUT" >&2
  fail "the packaged PDFium check should print exactly one line"
fi
printf 'Packaged check passed: %s\n' "$(cat "$OUT")"

NOENT_WORK="$WORK/noent"
mkdir -p "$NOENT_WORK"
ditto "$APP" "$NOENT_WORK/Ligpit.app"
NOENT_APP="$NOENT_WORK/Ligpit.app"
if ! codesign --force --sign - --options runtime "$NOENT_APP" >/dev/null 2>&1; then
  fail "could not re-sign the negative-control copy without entitlements"
fi
NOENT_ENTITLEMENTS="$WORK/noent-entitlements.plist"
codesign -d --entitlements :- "$NOENT_APP" >"$NOENT_ENTITLEMENTS" 2>/dev/null || true
if [ -s "$NOENT_ENTITLEMENTS" ] && grep -q 'disable-library-validation' "$NOENT_ENTITLEMENTS"; then
  fail "the negative-control copy still has com.apple.security.cs.disable-library-validation"
fi

NOENT_OUT="$WORK/noent.out"
NOENT_ERR="$WORK/noent.err"
set +e
env HOME="$WORK/home" "$NOENT_APP/Contents/MacOS/ligpit" --ligpit-pdf-self-check >"$NOENT_OUT" 2>"$NOENT_ERR"
NOENT_STATUS=$?
set -e

if printf '%s\n' "$SIP_OUTPUT" | grep -q 'System Integrity Protection status: enabled'; then
  if [ "$NOENT_STATUS" -eq 0 ]; then
    cat "$NOENT_OUT" >&2
    fail "the copy signed without the entitlement passed on this SIP-enabled Mac; library validation should reject the bundled PDFium"
  fi
  if ! grep -q '^PDF check failed: could not load the bundled PDFium library' "$NOENT_ERR"; then
    cat "$NOENT_ERR" >&2
    fail "the copy without the entitlement failed, but not because the bundled PDFium library could not be loaded"
  fi
  printf 'Packaged check without the entitlement failed as expected (exit %s)\n' "$NOENT_STATUS"
else
  printf 'NEGATIVE CONTROL NOT PROVEN: SIP is disabled on this machine, so the copy without the entitlement exited %s and cannot prove library validation; run this script on a real Mac with SIP enabled before releasing.\n' "$NOENT_STATUS"
fi
