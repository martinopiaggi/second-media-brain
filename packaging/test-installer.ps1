# Check the built Windows downloads: the portable app, a clean install, an upgrade, a refused downgrade and an uninstall.
#
#   pwsh -File packaging/test-installer.ps1 -Arch x64
#
# Run after build-installer.ps1, or with its output in target/installer, on Windows of the same architecture. It
# installs and removes the app for the current user, so it stops if the app is already installed.
param([ValidateSet('x64', 'arm64')][string]$Arch = 'x64')

$ErrorActionPreference = 'Stop'
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:DOTNET_NOLOGO = '1'

$root = Split-Path -Parent $PSScriptRoot
$packages = Join-Path $root 'target/installer'
$msi = (Resolve-Path "$packages/Second-Media-Brain-$Arch.msi").Path
$installed = Join-Path $env:LOCALAPPDATA 'Programs\Second Media Brain\second-media-brain.exe'
$work = Join-Path ([IO.Path]::GetTempPath()) "second-media-brain-test-$PID"

# Per-user MSI registrations aren't necessarily in HKCU's Uninstall key.
$upgradeCode = '{19BE4F3F-84ED-43B6-B184-B322B0655E00}'
function Get-Installed {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    foreach ($code in $installer.RelatedProducts($upgradeCode)) {
        $installer.ProductInfo($code, 'VersionString')
    }
}

function Invoke-Installer([string]$Option, [string]$Package, [int]$Expected) {
    $log = Join-Path $work 'msiexec.log'
    $arguments = $Option, "`"$Package`"", '/qn', '/norestart', '/l*v', "`"$log`""
    $process = Start-Process msiexec -ArgumentList $arguments -Wait -PassThru
    if ($process.ExitCode -ne $Expected) {
        Get-Content $log -Tail 80 | Write-Host
        throw "msiexec $Option $Package exited with $($process.ExitCode), not $Expected"
    }
}

function Assert-Installed([string]$Version) {
    if (-not (Test-Path $installed)) { throw "$installed is missing" }
    $found = @(Get-Installed)
    if ($found.Count -ne 1 -or $found[0] -ne $Version) { throw "Installed: '$($found -join ', ')', not $Version" }
    Write-Host "Verified installed MSI version $Version"
}

# The release executable has no console, so its output goes through a file.
function Test-App([string]$Exe) {
    $output = Join-Path $work 'output.txt'
    $example = Join-Path $root 'docs/library-format/example'
    $process = Start-Process $Exe -ArgumentList "`"$example`"", '--check' -RedirectStandardOutput $output -Wait -PassThru
    $text = Get-Content $output -Raw
    if ($process.ExitCode -ne 0 -or $text -notmatch 'catalog: 3 items ') {
        throw "$Exe exited with $($process.ExitCode): $text"
    }
}

if (Get-Installed) { throw 'Second Media Brain is already installed. Uninstall it before running this test.' }
New-Item -ItemType Directory $work | Out-Null
Push-Location $root
try {
    Expand-Archive "$packages/Second-Media-Brain-$Arch-portable.zip" "$work/portable"
    $exe = Join-Path $work 'portable/second-media-brain.exe'
    $notices = (Resolve-Path "$work/portable/NOTICE.txt").Path
    $license = (Resolve-Path "$work/portable/LICENSE").Path
    if ((Get-FileHash $license).Hash -ne (Get-FileHash "$root/LICENSE").Hash) { throw 'Wrong portable license' }
    Test-App $exe
    $built = [version](Get-Item $exe).VersionInfo.FileVersion
    $current = "$($built.Major).$($built.Minor).$($built.Revision)"

    # Builds up to 58 all shipped as 0.1.0.
    $older = Join-Path $work 'older.msi'
    dotnet tool restore --add-source https://api.nuget.org/v3/index.json
    if ($LASTEXITCODE -ne 0) { throw 'Could not restore WiX.' }
    dotnet tool run wix build -arch $Arch -o $older -d 'Version=0.1.0' -d "ExePath=$exe" `
        -d "NoticePath=$notices" -d "LicensePath=$license" -d "IconPath=$root/assets/icons/second-media-brain.ico" packaging/second-media-brain.wxs
    if ($LASTEXITCODE -ne 0) { throw 'Could not build the older installer.' }

    Invoke-Installer '/i' $older 0
    Assert-Installed '0.1.0'
    Invoke-Installer '/i' $msi 0
    Assert-Installed $current
    Invoke-Installer '/i' $older 1603
    Assert-Installed $current
    if (-not (Test-Path (Join-Path (Split-Path $installed) 'NOTICE.txt'))) { throw 'Missing third-party notices' }
    $installedLicense = Join-Path (Split-Path $installed) 'LICENSE'
    if ((Get-FileHash $installedLicense).Hash -ne (Get-FileHash $license).Hash) { throw 'Wrong installed license' }
    Test-App $installed
    Invoke-Installer '/x' $msi 0
    if ((Get-Installed) -or (Test-Path $installed)) { throw 'Uninstalling left the app behind.' }
    Invoke-Installer '/i' $msi 0
    Assert-Installed $current
    Invoke-Installer '/x' $msi 0
    Write-Host "Second Media Brain $current installs, upgrades 0.1.0, refuses a downgrade and uninstalls."
}
finally {
    Pop-Location
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
