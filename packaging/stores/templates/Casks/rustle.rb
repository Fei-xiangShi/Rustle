cask "rustle" do
  arch arm: "arm64", intel: "x86_64"

  version "@VERSION@"
  sha256 arm:   "@ARM@",
         intel: "@INTEL@"

  url "@HOME@/releases/download/v#{version}/rustle-macos-#{arch}.dmg"
  name "Rustle"
  desc "Native music player for local libraries and NetEase Cloud Music"
  homepage "@HOME@"

  app "Rustle.app"
end
