#!/bin/sh
# Builds dist-linux/tutti_VERSION_amd64.deb and tutti-VERSION-linux-x86_64.tar.gz.
# Needs: rustup, build-essential, pkg-config, libwebkit2gtk-4.1-dev, libgtk-3-dev,
# libasound2-dev, libjack-jackd2-dev, libxdo-dev, libssl-dev.  Build on the oldest system
# you want to support (see linux/docker-build.sh, which uses Ubuntu 22.04).
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
ARCH=$(dpkg --print-architecture 2>/dev/null || echo amd64)
OUT=dist-linux
PKG="$OUT/pkg"

echo "== compile"
cargo build --release -p tutti --features jack
cargo build --release -p tutti-server
rm -rf "$OUT"; mkdir -p "$PKG/DEBIAN" "$PKG/usr/bin" "$PKG/usr/share/applications" "$PKG/usr/share/doc/tutti"
for B in tutti tutti-cli tutti-relais tutti-server; do
  install -m 755 "target/release/$B" "$PKG/usr/bin/$B"
  strip "$PKG/usr/bin/$B"
done
for S in 512 256 128 64 48 32; do
  install -D -m 644 "linux/icons/$S.png" "$PKG/usr/share/icons/hicolor/${S}x${S}/apps/tutti.png"
done
install -m 644 README.md "$PKG/usr/share/doc/tutti/README.md"

cat > "$PKG/usr/share/applications/tutti.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Tutti
GenericName=Online rehearsal
GenericName[fr]=Répétition en ligne
Comment=Play music together online, with low latency
Comment[fr]=Jouer ensemble en ligne, à faible latence
Exec=tutti %u
Icon=tutti
Terminal=false
Categories=AudioVideo;Audio;Music;Network;
MimeType=x-scheme-handler/tutti;
StartupWMClass=tutti
DESKTOP
cat > "$PKG/usr/share/applications/tutti-relais.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Tutti Relay
Name[fr]=Tutti Relais
Comment=Host the meeting point of a Tutti rehearsal
Comment[fr]=Héberger le point de rendez-vous d'une répétition Tutti
Exec=tutti-relais
Icon=tutti
Terminal=false
Categories=AudioVideo;Audio;Network;
StartupWMClass=tutti-relais
DESKTOP

SIZE=$(du -sk "$PKG/usr" | cut -f1)
cat > "$PKG/DEBIAN/control" <<CONTROL
Package: tutti
Version: $VERSION
Section: sound
Priority: optional
Architecture: $ARCH
Installed-Size: $SIZE
Depends: libc6, libgtk-3-0, libwebkit2gtk-4.1-0, libasound2, libxdo3
Recommends: libjack-jackd2-0 | pipewire-jack
Maintainer: Tutti <noreply@openmindlab.fr>
Homepage: https://github.com/benasterisk/tutti
Description: Online music rehearsal with low latency
 Tutti lets musicians play together over the Internet: a relay that only
 forwards packets, clients that send 48 kHz audio as Opus or PCM, rooms
 encrypted end to end, chat, video and a backing track.
 This package holds the client (tutti), the relay with its window
 (tutti-relais, tutti-server) and a command-line tool (tutti-cli).
CONTROL
cat > "$PKG/DEBIAN/postinst" <<'POST'
#!/bin/sh
set -e
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q /usr/share/applications || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -f /usr/share/icons/hicolor || true
exit 0
POST
chmod 755 "$PKG/DEBIAN/postinst"

echo "== packages"
dpkg-deb --build --root-owner-group "$PKG" "$OUT/tutti_${VERSION}_${ARCH}.deb" >/dev/null
TAR="tutti-$VERSION-linux-x86_64"
mkdir -p "$OUT/$TAR"; cp "$PKG"/usr/bin/* "$OUT/$TAR/"; cp linux/icons/256.png "$OUT/$TAR/tutti.png"; cp README.md "$OUT/$TAR/"
tar -C "$OUT" -czf "$OUT/$TAR.tar.gz" "$TAR"; rm -rf "$OUT/$TAR" "$PKG"
ls -la "$OUT"
