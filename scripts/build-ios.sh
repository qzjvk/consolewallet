#!/usr/bin/env bash
# Build a standalone CONSOLE Wallet .app / .ipa on macOS with Xcode installed.
# Usage examples:
#   scripts/build-ios.sh --target sim --release --ipa
#   scripts/build-ios.sh --target device --release --sign "Apple Development: ..." --provisioning-profile ... --ipa
# The actual bundling lives in Rune's scripts/ios-app, which requires macOS/Xcode.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
RUNE_DIR="${RUNE_DIR:-}"
if [ -z "$RUNE_DIR" ]; then
  for cand in "$HOME/.cargo/git/checkouts"/rune-*/*/scripts/ios-app; do
    [ -x "$cand" ] && RUNE_DIR="$(cd "$(dirname "$cand")/.." && pwd)" && break
  done
fi
[ -n "$RUNE_DIR" ] && [ -x "$RUNE_DIR/scripts/ios-app" ] || {
  echo "Rune checkout with scripts/ios-app not found; set RUNE_DIR" >&2
  exit 1
}
command -v xcodebuild >/dev/null || {
  echo "iOS builds require macOS with Xcode; xcodebuild not found on this host" >&2
  exit 1
}

exec "$RUNE_DIR/scripts/ios-app" "$ROOT" \
  --manifest-path "$ROOT/Cargo.toml" \
  --name "CONSOLE Wallet" \
  --bundle-id link.qzjvk.consolewallet \
  --version 0.1.0 \
  --release "$@"
