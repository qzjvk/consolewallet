#!/usr/bin/env bash
# Install and launch the built CONSOLE Wallet APK on the connected ADB device.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APK="${1:-$ROOT/target/android/arm64-v8a/consolewallet-arm64-v8a.apk}"
[ -f "$APK" ] || { echo "APK not found: $APK (run scripts/build-android.sh first)" >&2; exit 1; }
adb install -r "$APK"
adb shell am start -n link.qzjvk.consolewallet/dev.rune.RuneActivity
