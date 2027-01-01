$ErrorActionPreference = 'Stop'
if (-not [Environment]::Is64BitOperatingSystem) { throw 'Rustle requires x64 Windows' }
$packageArgs = @{
    packageName = $env:ChocolateyPackageName
    fileType = 'msi'
    url64bit = '@BASE@/rustle-@VERSION@-windows-x86_64.msi'
    checksum64 = '@MSI@'
    checksumType64 = 'sha256'
    silentArgs = '/qn /norestart'
    validExitCodes = @(0, 1641, 3010)
}
Install-ChocolateyPackage @packageArgs
