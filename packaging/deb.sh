#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
binary=$1 out=$2
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
libc=$(objdump -T "$binary" | awk '/GLIBC_/ && $2 != "w"' | grep -oP 'GLIBC_\K[0-9.]+' | sort -V | tail -1)
root=$(mktemp -d); chmod 755 "$root"; trap 'rm -rf "$root"' EXIT
share=$root/usr/share
install -Dm755 "$binary" "$root/usr/bin/riff-player"
install -Dm644 packaging/riff-player.desktop "$share/applications/riff-player.desktop"
for size in 32x32 128x128 512x512; do
  source=packaging/icons/$size.png
  [ -f "$source" ] || source=packaging/icons/icon.png
  install -Dm644 "$source" "$share/icons/hicolor/$size/apps/riff-player.png"
done
install -Dm644 packaging/copyright "$share/doc/riff-player/copyright"
install -Dm644 crates/riff-gpui/assets/fonts/OFL.txt "$share/doc/riff-player/Inter-OFL.txt"
mkdir -p "$root/DEBIAN" "$out"
cat > "$root/DEBIAN/control" <<CONTROL
Package: riff-player
Version: $version
Architecture: amd64
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Maintainer: rootscripts, arZenox
Section: sound
Priority: optional
Homepage: https://github.com/arzenoxw8/riff-rust-port
Depends: libc6 (>= $libc), libgcc-s1, libasound2 | libasound2t64, libfontconfig1, libfreetype6, libxkbcommon0, libxkbcommon-x11-0, libxcb1, libwayland-client0, pipewire-alsa | libasound2-plugins, libvulkan1, mesa-vulkan-drivers | vulkan-icd, pulseaudio-utils
Recommends: ffmpeg, xdg-utils, xdg-desktop-portal, gnome-keyring | kwalletmanager
Conflicts: riff (<< 1.0)
Replaces: riff (<< 1.0)
Description: Riff - music player
 Riff is a native music player with streaming search, a local library,
 playlists, synced lyrics, an equalizer and visualizers.
CONTROL
dpkg-deb --root-owner-group -Zxz --build "$root" "$out/riff-player_${version}_amd64.deb"
