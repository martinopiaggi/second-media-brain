# Build the app for x64 or ARM64, with a portable archive and per-user installer.
#
#   powershell -File packaging/build-installer.ps1
#
# Needs the Rust toolchain and the .NET SDK. WiX is a
# repo-local dotnet tool (.config/dotnet-tools.json), restored into the user's NuGet cache; nothing is installed
# system-wide. The build number is the commit count, or BUILD_NUMBER for a source copy without the full Git history.
param([ValidateSet('x64', 'arm64')][string]$Arch = 'x64')

$ErrorActionPreference = 'Stop'
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:DOTNET_NOLOGO = '1'

function Invoke-Native([scriptblock]$Command) {
    & $Command
    if ($LASTEXITCODE -ne 0) { throw "Command failed with exit code ${LASTEXITCODE}: $Command" }
}

$root = Split-Path -Parent $PSScriptRoot
$givenBuild = $env:BUILD_NUMBER
Push-Location $root
try {
    if (-not $env:BUILD_NUMBER) {
        if ((git rev-parse --is-shallow-repository) -ne 'false') {
            throw 'The build number is the commit count: fetch the full Git history or set BUILD_NUMBER.'
        }
        $env:BUILD_NUMBER = git rev-list --count HEAD
    }
    $build = [int]$env:BUILD_NUMBER
    if ($build -lt 1 -or $build -gt 65535) { throw "BUILD_NUMBER must be 1 to 65535, not $build" }

    $metadata = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
    $version = $metadata.packages | Where-Object name -eq 'second-media-brain' | ForEach-Object version
    if (-not $version) { throw 'Could not read the second-media-brain version from cargo metadata.' }
    $parsed = [version]$version
    $msiVersion = "$($parsed.Major).$($parsed.Minor).$build"

    # A static C runtime, so a clean Windows needs no Visual C++ Redistributable.
    $target = if ($Arch -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { 'x86_64-pc-windows-msvc' }
    $flags = "target.$target.rustflags=['-Ctarget-feature=+crt-static']"
    Invoke-Native { cargo build --release --locked --bin second-media-brain --target $target --config $flags }

    $release = Join-Path $metadata.target_directory "$target/release"
    $exe = Join-Path $release 'second-media-brain.exe'
    $bytes = [IO.File]::ReadAllBytes($exe)
    $machine = [BitConverter]::ToUInt16($bytes, [BitConverter]::ToInt32($bytes, 60) + 4)
    $expected = if ($Arch -eq 'arm64') { 0xAA64 } else { 0x8664 }
    if ($machine -ne $expected) { throw "Unexpected architecture: $exe" }
    if ([Text.Encoding]::ASCII.GetString($bytes) -match '(?i)(vcruntime|msvcp)\d+(_\d+)?\.dll') {
        throw "$exe needs the Visual C++ Redistributable ($($Matches[0])). Is RUSTFLAGS set?"
    }
    $fileVersion = (Get-Item $exe).VersionInfo.FileVersion
    if ($fileVersion -ne "$version.$build") { throw "$exe says $fileVersion, not $version.$build" }
    $installerDir = Join-Path $metadata.target_directory 'installer'
    New-Item -ItemType Directory -Force $installerDir | Out-Null
    $notices = (Resolve-Path "$root/target/NOTICE.txt").Path
    $license = (Resolve-Path "$root/LICENSE").Path
    Compress-Archive -Path $exe,$notices,$license -DestinationPath "$installerDir/Second-Media-Brain-$Arch-portable.zip" -Force

    # The tool manifest names no package source, and a clean machine may have none configured.
    Invoke-Native { dotnet tool restore --add-source https://api.nuget.org/v3/index.json }

    $msi = Join-Path $installerDir "Second-Media-Brain-$Arch.msi"
    Invoke-Native {
        dotnet tool run wix build -arch $Arch -o $msi `
            -d "Version=$msiVersion" `
            -d "ExePath=$exe" `
            -d "NoticePath=$notices" `
            -d "LicensePath=$license" `
            -d "IconPath=$root/assets/icons/second-media-brain.ico" `
            packaging/second-media-brain.wxs
    }
    # `wix build` skips the ICE consistency checks; this runs them. ICE61 (same-version rebuilds) and ICE91 (a fixed
    # per-user folder) are intended.
    Invoke-Native { dotnet tool run wix msi validate -sice ICE61 -sice ICE91 $msi }
    Write-Host "Built $msi $msiVersion ($([math]::Round((Get-Item $msi).Length / 1MB, 2)) MB)"
}
finally {
    $env:BUILD_NUMBER = $givenBuild
    Pop-Location
}
