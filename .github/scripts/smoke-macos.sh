set -euo pipefail

arch=$1
test "$(uname -m)" = "$arch"
image="rustle-macos-$arch.dmg"
volume="$RUNNER_TEMP/rustle-volume"
app="$RUNNER_TEMP/Rustle.app"
hdiutil verify "$image"
hdiutil attach -readonly -nobrowse -mountpoint "$volume" "$image"
trap 'hdiutil detach "$volume"' EXIT
ditto "$volume/Rustle.app" "$app"
hdiutil detach "$volume"
trap - EXIT

binary="$app/Contents/MacOS/rustle"
test -x "$binary"
test "$(lipo -archs "$binary")" = "$arch"
otool -L "$binary"
codesign --verify --deep --strict --verbose=2 "$app"
plist="$app/Contents/Info.plist"
plutil -lint "$plist"
test "$(plutil -extract CFBundleIdentifier raw "$plist")" = life.fxs.rustle
test "$(plutil -extract CFBundleURLTypes.0.CFBundleURLSchemes.0 raw "$plist")" = rustle
test "$(plutil -extract CFBundleDocumentTypes.0.LSItemContentTypes.0 raw "$plist")" = public.mp3
test "$(plutil -extract CFBundleIconName raw "$plist")" = AppIcon
test -s "$app/Contents/Resources/AppIcon.icns"
xcrun assetutil --info "$app/Contents/Resources/Assets.car" > "$RUNNER_TEMP/catalog.json"
grep -q AppIcon "$RUNNER_TEMP/catalog.json"

open -n "$app"
swift - "$app" <<'SWIFT'
import AppKit
let path = CommandLine.arguments[1]
let deadline = Date().addingTimeInterval(45)
while Date() < deadline {
    let apps = NSRunningApplication.runningApplications(withBundleIdentifier: "life.fxs.rustle")
    if let app = apps.first(where: { $0.bundleURL?.path == path }) {
        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
        if windows.contains(where: {
            $0[kCGWindowOwnerPID as String] as? Int32 == app.processIdentifier &&
            $0[kCGWindowLayer as String] as? Int == 0
        }) {
            print("Rustle window visible, pid \(app.processIdentifier)")
            Thread.sleep(forTimeInterval: 10)
            guard !app.isTerminated else { fatalError("Rustle exited after showing a window") }
            app.terminate()
            exit(0)
        }
    }
    RunLoop.current.run(until: Date().addingTimeInterval(1))
}
fatalError("No visible Rustle window")
SWIFT
