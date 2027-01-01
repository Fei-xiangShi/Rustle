param(
    [Parameter(Mandatory)][string]$Directory,
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version
)
$ErrorActionPreference = 'Stop'
$executable = Join-Path $env:ProgramFiles 'Rustle\rustle.exe'
if (Test-Path $executable) { throw 'Use a clean Windows test machine without Rustle' }
$package = Get-Item (Join-Path $Directory "rustle.$Version.nupkg")
$before = (Get-FileHash $package.FullName).Hash
choco install rustle --version $Version --source $package.DirectoryName --yes --no-progress
if ($LASTEXITCODE -notin 0, 3010) { throw 'Chocolatey installation failed' }
if (!(Test-Path $executable)) { throw 'MSI did not install Rustle' }
choco uninstall rustle --yes --no-progress
if ($LASTEXITCODE -notin 0, 3010 -or (Test-Path $executable)) { throw 'Chocolatey removal failed' }
if ((Get-FileHash $package.FullName).Hash -ne $before) { throw 'Package changed during testing' }
exit 0
