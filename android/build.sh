#!/usr/bin/env bash
# Builds the LocalSend Lite APK without Gradle.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/android-sdk}}"

BT="${ANDROID_BUILD_TOOLS:-}"
if [ -z "$BT" ]; then
    if [ -d "$SDK/build-tools/35.0.0" ]; then
        BT="$SDK/build-tools/35.0.0"
    else
        BT="$(ls -d "$SDK"/build-tools/* 2>/dev/null | sort -V | tail -1)"
    fi
fi
PLATFORM="$SDK/platforms/android-35/android.jar"
if [ ! -f "$PLATFORM" ]; then
    PLATFORM="$(ls -d "$SDK"/platforms/android-*/android.jar 2>/dev/null | sort -V | tail -1)"
fi
if [ -z "${JAVA_HOME:-}" ] && [ -n "${PREFIX:-}" ] && [ -d "$PREFIX/lib/jvm/java-21-openjdk" ]; then
    JAVA_HOME="$PREFIX/lib/jvm/java-21-openjdk"
fi
if [ -n "${JAVA_HOME:-}" ]; then
    export PATH="$JAVA_HOME/bin:$PATH"
fi
if [ -n "${PREFIX:-}" ]; then
    export PATH="$PREFIX/bin:$PATH"
fi
AAPT2="${AAPT2:-}"
if [ -z "$AAPT2" ]; then
    if command -v aapt2 >/dev/null 2>&1; then
        AAPT2=aapt2
    else
        AAPT2="$BT/aapt2"
    fi
fi
if [ -z "${CARGO_TARGET_DIR:-}" ]; then
    if [ -n "${PREFIX:-}" ]; then
        CARGO_TARGET_DIR="$PREFIX/tmp/cargo-target"
    else
        CARGO_TARGET_DIR="$ROOT/../target"
    fi
fi
export CARGO_TARGET_DIR

# Cross-compiling on a non-Android host (e.g. GitHub Actions): use the NDK.
if [ -n "${ANDROID_NDK_HOME:-}" ]; then
    TC="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64"
    CLANG="$TC/bin/aarch64-linux-android26-clang"
    if [ ! -x "$CLANG" ]; then
        CLANG="$(ls "$TC"/bin/aarch64-linux-android*-clang 2>/dev/null | head -1)"
    fi
    if [ -n "$CLANG" ]; then
        export CC_aarch64_linux_android="$CLANG"
        export AR_aarch64_linux_android="$TC/bin/llvm-ar"
        export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CLANG"
    fi
fi

OUT="$ROOT/build"
CORE="$ROOT/../core"
MIN_SDK=26
TARGET_SDK=35

echo "==> [1/7] Compiling Rust core for aarch64-linux-android"
(cd "$CORE" && cargo build --release --target aarch64-linux-android --lib)
SO="$CARGO_TARGET_DIR/aarch64-linux-android/release/liblocalsend_core.so"
test -f "$SO"

echo "==> [2/7] Preparing build directory"
rm -rf "$OUT"
mkdir -p "$OUT/res" "$OUT/classes" "$OUT/dex" "$OUT/apk" "$OUT/lib/arm64-v8a"
cp "$SO" "$OUT/lib/arm64-v8a/liblocalsend_core.so"

echo "==> [3/7] Compiling resources"
"$AAPT2" compile --dir "$ROOT/res" -o "$OUT/res/resources.zip"

echo "==> [4/7] Linking resources + manifest"
"$AAPT2" link \
    -o "$OUT/base.apk" \
    -I "$PLATFORM" \
    --manifest "$ROOT/AndroidManifest.xml" \
    -R "$OUT/res/resources.zip" \
    -A "$ROOT/assets" \
    --java "$OUT/r" \
    --min-sdk-version "$MIN_SDK" \
    --target-sdk-version "$TARGET_SDK" \
    --auto-add-overlay

echo "==> [5/7] Compiling Java"
find "$ROOT/java" "$OUT/r" -name '*.java' > "$OUT/sources.txt"
javac --release 11 -encoding UTF-8 \
    -classpath "$PLATFORM" \
    -d "$OUT/classes" @"$OUT/sources.txt"
test -n "$(find "$OUT/classes" -name '*.class' -print -quit)"

echo "==> [6/7] Dexing"
mapfile -t CLASSES < <(find "$OUT/classes" -name '*.class')
"$BT/d8" --release --min-api "$MIN_SDK" --lib "$PLATFORM" --output "$OUT/dex" "${CLASSES[@]}"

echo "==> [7/7] Packaging + signing"
cp "$OUT/base.apk" "$OUT/unsigned.apk"
(cd "$OUT/dex" && jar uf "$OUT/unsigned.apk" classes.dex)
(cd "$OUT" && jar uf unsigned.apk lib/arm64-v8a/liblocalsend_core.so)

KS="$ROOT/debug.keystore"
if [ ! -f "$KS" ]; then
    keytool -genkeypair -keystore "$KS" -storepass android -keypass android \
        -alias androiddebugkey -dname "CN=Android Debug,O=Android,C=US" \
        -keyalg RSA -keysize 2048 -validity 10000 >/dev/null 2>&1
fi
"$BT/apksigner" sign --ks "$KS" --ks-pass pass:android --key-pass pass:android \
    --out "$OUT/RustySend.apk" "$OUT/unsigned.apk"

cp "$OUT/RustySend.apk" "$ROOT/RustySend.apk"
echo
echo "APK: $ROOT/RustySend.apk"
ls -lh "$ROOT/RustySend.apk"
"$BT/apksigner" verify --print-certs "$ROOT/RustySend.apk" | head -4
