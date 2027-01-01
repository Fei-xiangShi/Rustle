set -eu
version=${1:?version required}
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
sh packaging/linux/install.sh "$stage/usr"
install -Dm644 LICENSE "$stage/usr/share/doc/rustle/copyright"
rm "$stage/usr/share/licenses/rustle/LICENSE"
rmdir "$stage/usr/share/licenses/rustle" "$stage/usr/share/licenses"
mkdir "$stage/DEBIAN"
cat > "$stage/DEBIAN/control" <<EOF
Package: rustle
Version: $version
Architecture: amd64
Section: sound
Priority: optional
Maintainer: FXS <admin@fxs.life>
Homepage: https://github.com/Fei-xiangShi/Rustle
Depends: libc6 (>= 2.35), libgcc-s1, libasound2t64 | libasound2, libxkbcommon-x11-0, libwayland-client0, libx11-6, libxcursor1, libxi6, libxrandr2, libegl1
Recommends: libvulkan1, ffmpeg
Description: native player for local libraries and NetEase Cloud Music
 Rustle supports music streaming, local playlists and synchronized lyrics.
EOF
dpkg-deb --root-owner-group -Zxz --build "$stage" "rustle_${version}_amd64.deb"
