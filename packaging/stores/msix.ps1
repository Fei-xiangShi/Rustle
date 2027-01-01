$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$version = [version]$env:VERSION
$stage = Join-Path $env:RUNNER_TEMP 'msix-stage'
New-Item -ItemType Directory "$stage/Assets" | Out-Null
$env:RUSTLE_WINDOWS_PACKAGE = 'store'
cargo build --locked --release -p rustle --bin rustle
Copy-Item target/release/rustle.exe $stage
Copy-Item LICENSE "$stage/LICENSE.txt"
foreach ($size in 44, 50, 150) {
    magick assets/icons/icon.png -resize "${size}x${size}!" -depth 8 "PNG32:$stage/Assets/Logo$size.png"
}
[xml]$manifest = Get-Content -Raw "$PSScriptRoot/AppxManifest.xml"
$manifest.Package.Identity.Version = "$($version.Major + 1).$($version.Minor).$($version.Build).0"
$manifest.Package.Identity.Name = $env:MSIX_NAME
$manifest.Package.Identity.Publisher = $env:MSIX_PUBLISHER
$manifest.Package.Properties.PublisherDisplayName = $env:MSIX_PUBLISHER_DISPLAY_NAME
$manifest.Save("$stage/AppxManifest.xml")
$tool = Get-ChildItem "${env:ProgramFiles(x86)}/Windows Kits/10/bin/*/x64/makeappx.exe" |
    Sort-Object FullName -Descending | Select-Object -First 1
if (!$tool) { throw 'Windows SDK MakeAppx.exe not found' }
& $tool.FullName pack /d $stage /p "rustle-$version-x64.msix" /o
