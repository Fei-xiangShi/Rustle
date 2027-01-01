set -eu
prefix=${1:?installation prefix required}
app_id=life.fxs.rustle
install -Dm755 target/release/rustle "$prefix/bin/rustle"
install -Dm644 "packaging/linux/$app_id.desktop" "$prefix/share/applications/$app_id.desktop"
install -Dm644 "packaging/linux/$app_id.metainfo.xml" "$prefix/share/metainfo/$app_id.metainfo.xml"
install -Dm644 assets/icons/icon_256.png "$prefix/share/icons/hicolor/256x256/apps/$app_id.png"
install -Dm644 LICENSE "$prefix/share/licenses/rustle/LICENSE"
