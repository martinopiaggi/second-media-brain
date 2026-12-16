# Regenerate the Windows, in-app and browser extension icons from the transparent master.
# Needs only Windows PowerShell and System.Drawing.
#
#   powershell -File assets/icons/generate-icon.ps1 [-PreviewDir <dir>]
#
# -PreviewDir also writes one PNG per size, for checking the small ones by eye.
param([string]$PreviewDir)

Add-Type -AssemblyName System.Drawing

$sizes = 16, 20, 24, 32, 40, 48, 64, 96, 128, 256
$out = Join-Path $PSScriptRoot 'second-media-brain.ico'

$source = [System.Drawing.Image]::FromFile((Join-Path $PSScriptRoot 'brain-1024.png'))
$extension = Join-Path $PSScriptRoot '../../extension/icons'

function DrawIcon([int]$size) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.PixelOffsetMode = 'HighQuality'
    $g.DrawImage($source, 0, 0, $size, $size)
    $g.Dispose()
    $bmp
}

$images = foreach ($size in $sizes) {
    $bmp = DrawIcon $size
    $stream = New-Object System.IO.MemoryStream
    $bmp.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
    if ($PreviewDir) {
        New-Item -ItemType Directory -Force $PreviewDir | Out-Null
        $bmp.Save((Join-Path $PreviewDir "icon-$size.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    }
    if ($size -in 16, 32, 48, 128) {
        [System.IO.File]::WriteAllBytes((Join-Path $extension "icon$size.png"), $stream.ToArray())
    }
    if ($size -eq 128) {
        [System.IO.File]::WriteAllBytes((Join-Path $PSScriptRoot 'brain-128.png'), $stream.ToArray())
    }
    $bmp.Dispose()
    [pscustomobject]@{ Size = $size; Png = $stream.ToArray() }
    $stream.Dispose()
}
$source.Dispose()

# ICONDIR, then one ICONDIRENTRY per image, then the PNG payloads.
$file = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $file
$w.Write([uint16]0)
$w.Write([uint16]1)
$w.Write([uint16]$images.Count)
$offset = 6 + 16 * $images.Count
foreach ($image in $images) {
    $dimension = if ($image.Size -ge 256) { 0 } else { $image.Size }  # 0 means 256
    $w.Write([byte]$dimension)
    $w.Write([byte]$dimension)
    $w.Write([byte]0)       # palette colours
    $w.Write([byte]0)       # reserved
    $w.Write([uint16]1)     # colour planes
    $w.Write([uint16]32)    # bits per pixel
    $w.Write([uint32]$image.Png.Length)
    $w.Write([uint32]$offset)
    $offset += $image.Png.Length
}
foreach ($image in $images) { $w.Write($image.Png) }
$w.Flush()
[System.IO.File]::WriteAllBytes($out, $file.ToArray())
Write-Host "Wrote $out ($($file.Length) bytes, sizes: $($sizes -join ', '))"
