set -eu
mkdir -p build/macos/AppIcon.icon/Assets
cp assets/icons/icon.png build/macos/AppIcon.icon/Assets/icon.png
cat > build/macos/AppIcon.icon/icon.json <<'JSON'
{
  "fill" : {
    "automatic-gradient" : "extended-srgb:0.00000,0.53333,1.00000,1.00000"
  },
  "groups" : [
    {
      "layers" : [
        {
          "blend-mode" : "normal",
          "fill" : "automatic",
          "glass" : false,
          "hidden" : false,
          "image-name" : "icon.png",
          "name" : "icon",
          "position" : {
            "scale" : 0.725,
            "translation-in-points" : [
              0,
              0
            ]
          }
        }
      ],
      "shadow" : {
        "kind" : "neutral",
        "opacity" : 0.5
      },
      "translucency" : {
        "enabled" : true,
        "value" : 0.5
      }
    }
  ],
  "supported-platforms" : {
    "circles" : [
      "watchOS"
    ],
    "squares" : "shared"
  }
}
JSON
xcrun actool build/macos/AppIcon.icon --compile "Rustle.app/Contents/Resources" --output-format human-readable-text --notices --warnings --errors --output-partial-info-plist build/macos/appicon-partial.plist --app-icon AppIcon --include-all-app-icons --enable-on-demand-resources NO --development-region en --target-device mac --minimum-deployment-target 26.0 --platform macosx
