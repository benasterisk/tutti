#!/bin/sh
# Builds dist-mac/Tutti.app and "dist-mac/Tutti Relais.app" for Intel and Apple Silicon
# Macs (universal binaries), signs them ad hoc and zips them. Run on a Mac with the
# Xcode command line tools and rustup.   TUTTI_ARCHS="x86_64" builds for Intel only.
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=10.15
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
ARCHS="${TUTTI_ARCHS:-x86_64 aarch64}"
OUT=dist-mac
BINS="tutti tutti-cli tutti-relais tutti-server"

echo "== compile ($ARCHS)"
for A in $ARCHS; do
  rustup target add "$A-apple-darwin" >/dev/null
  cargo build --release --target "$A-apple-darwin" -p tutti -p tutti-server
done
rm -rf "$OUT"; mkdir -p "$OUT/bin"
for B in $BINS; do
  SRC=""
  for A in $ARCHS; do SRC="$SRC target/$A-apple-darwin/release/$B"; done
  lipo -create $SRC -output "$OUT/bin/$B"
done

echo "== icon"
SET="$OUT/Tutti.iconset"; mkdir -p "$SET"
for S in 16 32 128 256 512; do
  sips -z $S $S app/icon-1024.png --out "$SET/icon_${S}x${S}.png" >/dev/null
  sips -z $((S * 2)) $((S * 2)) app/icon-1024.png --out "$SET/icon_${S}x${S}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o "$OUT/Tutti.icns"; rm -rf "$SET"

# bundle NAME EXECUTABLE IDENTIFIER EXTRA_PLIST_KEYS OTHER_BINARIES...
bundle() {
  NAME="$1"; APP="$OUT/$1.app"; EXE="$2"; ID="$3"; KEYS="$4"; shift 4
  mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
  cp "$OUT/bin/$EXE" "$APP/Contents/MacOS/"
  for B in "$@"; do cp "$OUT/bin/$B" "$APP/Contents/MacOS/"; done
  cp "$OUT/Tutti.icns" "$APP/Contents/Resources/Tutti.icns"
  cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleExecutable</key><string>$EXE</string>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleIconFile</key><string>Tutti</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>10.15</string>
  <key>NSHighResolutionCapable</key><true/>
  $KEYS
</dict></plist>
PLIST
  codesign --force --deep -s - "$APP"
  (cd "$OUT" && ditto -c -k --keepParent "$NAME.app" "$(echo "$NAME" | tr ' ' '-')-$VERSION-mac.zip")
}

echo "== bundles"
bundle "Tutti" tutti fr.openmindlab.tutti "
  <key>NSMicrophoneUsageDescription</key><string>Tutti sends your instrument or your voice to the musicians of your room.</string>
  <key>NSCameraUsageDescription</key><string>Tutti shows your camera to the musicians of your room when you turn it on.</string>
  <key>NSLocalNetworkUsageDescription</key><string>Tutti reaches the relay of your rehearsal on the local network.</string>
  <key>CFBundleURLTypes</key><array><dict>
    <key>CFBundleURLName</key><string>Tutti invitation</string>
    <key>CFBundleURLSchemes</key><array><string>tutti</string></array>
  </dict></array>" tutti-cli
bundle "Tutti Relais" tutti-relais fr.openmindlab.tutti.relais "" tutti-server
rm -f "$OUT/Tutti.icns"
ls -la "$OUT" "$OUT/bin"
