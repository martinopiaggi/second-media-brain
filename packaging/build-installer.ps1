# Build the app and CLI for x64 or ARM64, with a portable archive and per-user installer.
#
#   powershell -File packaging/build-installer.ps1
#
# Needs the Rust toolchain and the .NET SDK. WiX is a
# repo-local dotnet tool (.config/dotnet-tools.json), restored into the user's NuGet cache; nothing is installed
# system-wide.
param([ValidateSet('x64', 'arm64')][string]$Arch = 'x64')

$ErrorActionPreference = 'Stop'
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:DOTNET_NOLOGO = '1'

function Invoke-Native([scriptblock]$Command) {
    & $Command
    if ($LASTEXITCODE -ne 0) { throw "Command failed with exit code ${LASTEXITCODE}: $Command" }
}

$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $target = if ($Arch -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { 'x86_64-pc-windows-msvc' }
    Invoke-Native { cargo build --release --locked --bins --target $target }

    $metadata = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
    $version = $metadata.packages | Where-Object name -eq 'second-media-brain' | ForEach-Object version
    if (-not $version) { throw 'Could not read the second-media-brain version from cargo metadata.' }
    $release = Join-Path $metadata.target_directory "$target/release"
    $exe = Join-Path $release 'second-media-brain.exe'
    $cli = Join-Path $release 'smb.exe'
    foreach ($path in @($exe, $cli)) {
        $bytes = [IO.File]::ReadAllBytes($path)
        $machine = [BitConverter]::ToUInt16($bytes, [BitConverter]::ToInt32($bytes, 60) + 4)
        $expected = if ($Arch -eq 'arm64') { 0xAA64 } else { 0x8664 }
        if ($machine -ne $expected) { throw "Unexpected architecture: $path" }
    }
    if ($Arch -eq 'x64') { Invoke-Native { & $cli --help } }
    $installerDir = Join-Path $metadata.target_directory 'installer'
    New-Item -ItemType Directory -Force $installerDir | Out-Null
    Compress-Archive -Path $exe,$cli -DestinationPath "$installerDir/Second-Media-Brain-$Arch-portable.zip" -Force

    # The tool manifest names no package source, and a clean machine may have none configured.
    Invoke-Native { dotnet tool restore --add-source https://api.nuget.org/v3/index.json }

    $msi = Join-Path $installerDir "Second-Media-Brain-$Arch.msi"
    Invoke-Native {
        dotnet tool run wix build -arch $Arch -o $msi `
            -d "Version=$version" `
            -d "ExePath=$exe" `
            -d "CliPath=$cli" `
            -d "IconPath=$root/assets/icons/second-media-brain.ico" `
            packaging/second-media-brain.wxs
    }
    # `wix build` skips the ICE consistency checks; this runs them. ICE61 (same-version upgrades) and ICE91 (a fixed
    # per-user folder) are intended.
    Invoke-Native { dotnet tool run wix msi validate -sice ICE61 -sice ICE91 $msi }
    Write-Host "Built $msi ($([math]::Round((Get-Item $msi).Length / 1MB, 2)) MB)"
}
finally {
    Pop-Location
}
