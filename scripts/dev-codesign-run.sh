#!/usr/bin/env sh
# Cargo `runner` for the macOS host targets (wired in flake.nix devshell).
#
# Signs the dev `burnrate` binary with the same stable identity and bundle
# identifier (`com.jamesbrink.burnrate`) as release builds so macOS Keychain
# "Always Allow" grants stay valid across dev and release rebuilds.
set -eu

BIN="$1"
shift

if [ "$(basename "$BIN")" = "burnrate" ] \
  && [ -z "${BURNRATE_NO_SIGN:-}" ] \
  && command -v codesign >/dev/null 2>&1 \
  && command -v security >/dev/null 2>&1; then
  IDENTITY="${APPLE_SIGNING_IDENTITY:-}"
  if [ -z "$IDENTITY" ]; then
    IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null \
      | sed -nE 's/^[[:space:]]*[0-9]+\)[[:space:]]+([0-9A-F]+)[[:space:]]+"Developer ID Application:.*$/\1/p' \
      | head -1)"
  fi
  if [ -z "$IDENTITY" ] && [ -f "${HOME}/.burnrate-dev-codesign-authorized" ]; then
    IDENTITY="$(security find-certificate -a -Z -c burnrate-dev "${HOME}/Library/Keychains/login.keychain-db" 2>/dev/null \
      | awk '/SHA-1/{print $NF; exit}')"
  fi
  if [ -n "$IDENTITY" ]; then
    codesign --force --identifier com.jamesbrink.burnrate --sign "$IDENTITY" "$BIN" >/dev/null 2>&1 || true
  fi
fi

exec "$BIN" "$@"
