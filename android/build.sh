#!/usr/bin/env bash
# Builds dist/tutti.apk (arm64 + arm 32-bit) without Gradle: cargo for the native library,
# then the SDK's own tools (aapt2, javac, d8, zipalign, apksigner).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && (pwd -W 2>/dev/null || pwd))"
TOOLS="${TUTTI_ANDROID_TOOLS:-D:/tools/android}"
export JAVA_HOME="$TOOLS/jdk"
SDK="$TOOLS/sdk"; NDK="$SDK/ndk/26.3.11579264"; BT="$SDK/build-tools/34.0.0"
JAR="$SDK/platforms/android-34/android.jar"
LLVM="$NDK/toolchains/llvm/prebuilt/windows-x86_64/bin"
API=26
OUT="$ROOT/target-android/apk"; rm -rf "$OUT"; mkdir -p "$OUT/classes" "$ROOT/dist"

echo "== native library"
export CARGO_TARGET_DIR="$ROOT/target-android"
export ANDROID_NDK_HOME="$NDK" ANDROID_NDK_ROOT="$NDK"
export AR_aarch64_linux_android="$LLVM/llvm-ar.exe" AR_armv7_linux_androideabi="$LLVM/llvm-ar.exe"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$LLVM/aarch64-linux-android$API-clang.cmd"
export CC_aarch64_linux_android="$LLVM/aarch64-linux-android$API-clang.cmd"
export CXX_aarch64_linux_android="$LLVM/aarch64-linux-android$API-clang++.cmd"
export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER="$LLVM/armv7a-linux-androideabi$API-clang.cmd"
export CC_armv7_linux_androideabi="$LLVM/armv7a-linux-androideabi$API-clang.cmd"
export CXX_armv7_linux_androideabi="$LLVM/armv7a-linux-androideabi$API-clang++.cmd"
# Two libraries: 64-bit phones, and 32-bit ones (many entry-level Galaxy A run a 32-bit Android).
for pair in aarch64-linux-android:arm64-v8a:aarch64-linux-android armv7-linux-androideabi:armeabi-v7a:arm-linux-androideabi; do
  IFS=: read -r TARGET ABI SYSLIB <<< "$pair"
  mkdir -p "$OUT/lib/$ABI"
  (cd "$ROOT" && cargo build --release --target "$TARGET" -p tutti-android)
  cp "$ROOT/target-android/$TARGET/release/libtutti_android.so" "$OUT/lib/$ABI/"
  "$LLVM/llvm-strip.exe" "$OUT/lib/$ABI/libtutti_android.so"
  # If the library wants the shared C++ runtime, ship it too.
  if "$LLVM/llvm-readelf.exe" -d "$OUT/lib/$ABI/libtutti_android.so" | grep -q "libc++_shared"; then
    cp "$NDK/toolchains/llvm/prebuilt/windows-x86_64/sysroot/usr/lib/$SYSLIB/libc++_shared.so" "$OUT/lib/$ABI/"
  fi
done

echo "== resources and code"
VERSION=$(grep -m1 '^version' "$ROOT/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')
"$BT/aapt2.exe" compile --dir "$ROOT/android/res" -o "$OUT/res.zip"
"$BT/aapt2.exe" link -o "$OUT/base.apk" -I "$JAR" --manifest "$ROOT/android/AndroidManifest.xml" \
  --min-sdk-version $API --target-sdk-version 34 --version-code "${TUTTI_VERSION_CODE:-12}" --version-name "$VERSION" --java "$OUT/gen" "$OUT/res.zip"
"$JAVA_HOME/bin/javac" -source 11 -target 11 -Xlint:-options -classpath "$JAR" -d "$OUT/classes" "$ROOT"/android/java/fr/openmindlab/tutti/*.java $(find "$OUT/gen" -name "*.java")
(cd "$OUT" && "$BT/d8.bat" --lib "$JAR" --min-api $API --output . $(find classes -name '*.class'))

echo "== package and sign"
(cd "$OUT" && python - <<'PY'
import zipfile, glob
with zipfile.ZipFile("base.apk", "a") as z:
    z.write("classes.dex", "classes.dex", zipfile.ZIP_DEFLATED)
    for so in glob.glob("lib/*/*.so"):
        z.write(so, so.replace("\\", "/"), zipfile.ZIP_STORED)
PY
)
"$BT/zipalign.exe" -p -f 4 "$OUT/base.apk" "$OUT/aligned.apk"
KEY="$TOOLS/tutti-debug.keystore"
if [ ! -f "$KEY" ]; then
  "$JAVA_HOME/bin/keytool" -genkeypair -keystore "$KEY" -storepass android -keypass android -alias tutti \
    -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=Tutti debug" >/dev/null 2>&1
fi
"$BT/apksigner.bat" sign --ks "$KEY" --ks-pass pass:android --key-pass pass:android --out "$ROOT/dist/tutti.apk" "$OUT/aligned.apk"
"$BT/apksigner.bat" verify "$ROOT/dist/tutti.apk" && ls -la "$ROOT/dist/tutti.apk"
