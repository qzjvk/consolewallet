#!/usr/bin/env bash
# Build a signed CONSOLE Wallet APK without Gradle.
# Requirements: ANDROID_HOME (platform + build-tools + NDK), JAVA_HOME with keytool,
# kotlinc on PATH, Rust with aarch64-linux-android target, and a Rune source checkout.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/android-sdk}}"
NDK="${ANDROID_NDK_LATEST_HOME:-${ANDROID_NDK_HOME:-}}"
if [ -z "$NDK" ] && [ -d "$SDK/ndk" ]; then
  NDK="$(ls -1d "$SDK"/ndk/* 2>/dev/null | sort -V | tail -n 1)"
fi
RUNE_DIR="${RUNE_DIR:-$HOME/.cargo/git/checkouts/rune-c9b805e9ed8a3730/8191e98}"
BUILD_TOOLS="$(ls -1d "$SDK"/build-tools/* 2>/dev/null | sort -V | tail -n 1)"
PLATFORM_DIR="$(ls -1d "$SDK"/platforms/android-* 2>/dev/null | sort -V | tail -n 1)"
ANDROID_JAR="$PLATFORM_DIR/android.jar"
ABI="${ABI:-arm64-v8a}"
TARGET="aarch64-linux-android"
NDK_PREFIX="aarch64-linux-android"
NDK_BIN="$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin"
CC_PATH="$NDK_BIN/${NDK_PREFIX}26-clang"
OUT="$ROOT/target/android/$ABI"
PROFILE="${PROFILE:-release}"
CARGO_PROFILE_ARGS=()
[ "$PROFILE" = release ] && CARGO_PROFILE_ARGS=(--release)

for f in "$ANDROID_JAR" "$BUILD_TOOLS/aapt2" "$BUILD_TOOLS/d8" "$BUILD_TOOLS/zipalign" "$BUILD_TOOLS/apksigner" "$CC_PATH"; do
  [ -e "$f" ] || { echo "missing required Android tool: $f" >&2; exit 1; }
done
command -v kotlinc >/dev/null || { echo "kotlinc not found on PATH" >&2; exit 1; }
command -v keytool >/dev/null || { echo "keytool not found on PATH" >&2; exit 1; }

export CC_aarch64_linux_android="$CC_PATH"
export AR_aarch64_linux_android="$NDK_BIN/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_PATH"

echo "Building libconsolewallet.so ($TARGET, $PROFILE)..."
cd "$ROOT"
CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-false}" \
CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-16}" \
cargo build --lib --target "$TARGET" "${CARGO_PROFILE_ARGS[@]}"
SO_PATH="$ROOT/target/$TARGET/$PROFILE/libconsolewallet.so"
[ -f "$SO_PATH" ] || { echo "missing $SO_PATH" >&2; exit 1; }

rm -rf "$OUT"
mkdir -p "$OUT/classes" "$OUT/dex" "$OUT/apk/lib/$ABI"
"$BUILD_TOOLS/aapt2" link -I "$ANDROID_JAR" --manifest "$ROOT/AndroidManifest.xml" -o "$OUT/unaligned.apk"

echo "Compiling Rune Android Kotlin host..."
kotlinc -cp "$ANDROID_JAR" -jvm-target 11 -d "$OUT/classes.jar" "$RUNE_DIR"/crates/rune/android/src/main/java/dev/rune/*.kt
KOTLINC_BIN="$(command -v kotlinc)"
KOTLIN_HOME="$(cd "$(dirname "$KOTLINC_BIN")/.." && pwd)"
KOTLIN_STDLIB=""
for cand in "$KOTLIN_HOME/lib/kotlin-stdlib.jar" "$KOTLIN_HOME/libexec/lib/kotlin-stdlib.jar"; do
  [ -f "$cand" ] && KOTLIN_STDLIB="$cand" && break
done
D8_INPUTS=("$OUT/classes.jar")
[ -n "$KOTLIN_STDLIB" ] && D8_INPUTS+=("$KOTLIN_STDLIB")
"$BUILD_TOOLS/d8" --lib "$ANDROID_JAR" --min-api 26 --output "$OUT/dex" "${D8_INPUTS[@]}"
cp "$OUT"/dex/classes*.dex "$OUT/apk/"

STAGED_SO="$OUT/apk/lib/$ABI/libconsolewallet.so"
if [ -x "$NDK_BIN/llvm-strip" ] && [ "$PROFILE" = release ]; then
  "$NDK_BIN/llvm-strip" --strip-debug -o "$STAGED_SO" "$SO_PATH" || cp "$SO_PATH" "$STAGED_SO"
else
  cp "$SO_PATH" "$STAGED_SO"
fi

echo "Packaging APK..."
python3 - "$OUT/unaligned.apk" "$OUT/apk" "$ABI" <<'PY'
import pathlib, sys, zipfile
apk, stage, abi = sys.argv[1:4]
with zipfile.ZipFile(apk, "a") as z:
    for dex in sorted(pathlib.Path(stage).glob("classes*.dex")):
        z.write(dex, dex.name, compress_type=zipfile.ZIP_DEFLATED)
    so = pathlib.Path(stage) / "lib" / abi / "libconsolewallet.so"
    z.write(so, f"lib/{abi}/libconsolewallet.so", compress_type=zipfile.ZIP_STORED)
PY
"$BUILD_TOOLS/zipalign" -P 16 -f 4 "$OUT/unaligned.apk" "$OUT/aligned.apk"
"$BUILD_TOOLS/zipalign" -c -P 16 4 "$OUT/aligned.apk"

KEYSTORE="$HOME/.android/debug.keystore"
if [ ! -f "$KEYSTORE" ]; then
  mkdir -p "$(dirname "$KEYSTORE")"
  keytool -genkeypair -v -keystore "$KEYSTORE" -storepass android -alias androiddebugkey \
    -keypass android -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=Android Debug,O=Android,C=US" >/dev/null 2>&1
fi
"$BUILD_TOOLS/apksigner" sign --ks "$KEYSTORE" --ks-pass pass:android --key-pass pass:android \
  --out "$OUT/consolewallet-$ABI.apk" "$OUT/aligned.apk"
"$BUILD_TOOLS/apksigner" verify "$OUT/consolewallet-$ABI.apk"
echo "APK: $OUT/consolewallet-$ABI.apk"
