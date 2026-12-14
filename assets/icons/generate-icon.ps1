# Draws the Second Media Brain app icon, the abacus of the web app's favicon (the emoji 🧮), at every size Windows asks for,
# and writes them into one PNG-compressed .ico. Needs only Windows PowerShell and System.Drawing.
#
#   powershell -File assets/icons/generate-icon.ps1 [-PreviewDir <dir>]
#
# -PreviewDir also writes one PNG per size, for checking the small ones by eye.
param([string]$PreviewDir)

Add-Type -AssemblyName System.Drawing

$sizes = 16, 20, 24, 32, 40, 48, 64, 256
$out = Join-Path $PSScriptRoot 'second-media-brain.ico'

function Rgb([string]$hex, [int]$alpha = 255) {
    [System.Drawing.Color]::FromArgb($alpha, [System.Drawing.ColorTranslator]::FromHtml($hex))
}

function Gradient($box, [string[]]$colors, [single[]]$stops) {
    $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush $box, (Rgb $colors[0]), (Rgb $colors[-1]), 90.0
    $blend = New-Object System.Drawing.Drawing2D.ColorBlend
    $blend.Colors = [System.Drawing.Color[]]@($colors | ForEach-Object { Rgb $_ })
    $blend.Positions = $stops
    $brush.InterpolationColors = $blend
    $brush
}

# The emoji's layout in a 256-unit square: four rods, one bead each above the beam, four below. Below 40 pixels
# that many beads blur into a red smear, so small icons have three rods, a thicker frame and bigger beads.
$detailed = @{
    Frame = 20; Wall = 19; Beam = @(84, 100); Rod = 4; Bead = @(41, 21)
    Rods = @(
        @{ X = 66; Top = @(47); Bottom = @(112, 160, 182, 204) },
        @{ X = 107; Top = @(74); Bottom = @(112, 134, 156, 178) },
        @{ X = 149; Top = @(74); Bottom = @(112, 134, 182, 204) },
        @{ X = 190; Top = @(74); Bottom = @(112, 160, 182, 204) }
    )
}
$simple = @{
    Frame = 8; Wall = 30; Beam = @(92, 116); Rod = 10; Bead = @(52, 34)
    Rods = @(
        @{ X = 74; Top = @(57); Bottom = @(135, 196) },
        @{ X = 128; Top = @(74); Bottom = @(135, 169) },
        @{ X = 182; Top = @(74); Bottom = @(135, 196) }
    )
}

function Wood($g, $x, $y, $w, $h) {
    $box = New-Object System.Drawing.RectangleF $x, $y, $w, $h
    $g.FillRectangle((Gradient $box @('#e2a862', '#c27f3c', '#9c5a22') @(0, 0.5, 1)), $box)
}

function Bead($g, [single]$cx, [single]$cy, [single]$w, [single]$h) {
    $l = $cx - $w / 2; $r = $cx + $w / 2; $t = $cy - $h / 2; $b = $cy + $h / 2
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $path.AddBezier($l, $cy, ($l + $w * 0.22), $t, ($r - $w * 0.22), $t, $r, $cy)
    $path.AddBezier($r, $cy, ($r - $w * 0.22), $b, ($l + $w * 0.22), $b, $l, $cy)
    $path.CloseFigure()
    $box = New-Object System.Drawing.RectangleF $l, $t, $w, $h
    $g.FillPath((Gradient $box @('#ff7a6b', '#ec2a1c', '#b80c05', '#760000') @(0, 0.3, 0.65, 1)), $path)
    $shine = New-Object System.Drawing.SolidBrush (Rgb '#ffffff' 110)
    $g.FillEllipse($shine, ($cx - $w * 0.24), ($t + $h * 0.14), ($w * 0.48), ($h * 0.22))
}

function DrawIcon([int]$size) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.ScaleTransform($size / 256.0, $size / 256.0)
    $plan = if ($size -ge 40) { $detailed } else { $simple }

    $outer = $plan.Frame
    $inner = $outer + $plan.Wall
    $span = 256 - 2 * $outer
    $hole = 256 - 2 * $inner
    foreach ($rod in $plan.Rods) {
        $g.FillRectangle((New-Object System.Drawing.SolidBrush (Rgb '#8a5526')), ($rod.X - $plan.Rod / 2), $inner, $plan.Rod, $hole)
    }
    Wood $g $inner $plan.Beam[0] $hole ($plan.Beam[1] - $plan.Beam[0])
    foreach ($rod in $plan.Rods) {
        foreach ($y in $rod.Top + $rod.Bottom) { Bead $g $rod.X $y $plan.Bead[0] $plan.Bead[1] }
    }

    # The frame last, over the ends of the rods: four mitred boards, lit from the top left.
    $ring = New-Object System.Drawing.Drawing2D.GraphicsPath
    $ring.FillMode = 'Alternate'
    $ring.AddRectangle((New-Object System.Drawing.RectangleF $outer, $outer, $span, $span))
    $ring.AddRectangle((New-Object System.Drawing.RectangleF $inner, $inner, $hole, $hole))
    $frameBox = New-Object System.Drawing.RectangleF $outer, $outer, $span, $span
    $g.FillPath((Gradient $frameBox @('#e8b06a', '#c98a45', '#a2622a') @(0, 0.5, 1)), $ring)
    if ($size -ge 32) {
        $edge = [single](256 / $size)
        $g.DrawRectangle((New-Object System.Drawing.Pen (Rgb '#6e3f15'), $edge), $inner, $inner, $hole, $hole)
        $g.DrawRectangle((New-Object System.Drawing.Pen (Rgb '#6e3f15'), $edge), $outer, $outer, $span, $span)
        $mitre = New-Object System.Drawing.Pen (Rgb '#8a5526' 140), $edge
        $g.DrawLine($mitre, $outer, $outer, $inner, $inner)
        $g.DrawLine($mitre, ($outer + $span), $outer, ($inner + $hole), $inner)
        $g.DrawLine($mitre, $outer, ($outer + $span), $inner, ($inner + $hole))
        $g.DrawLine($mitre, ($outer + $span), ($outer + $span), ($inner + $hole), ($inner + $hole))
    }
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
    $bmp.Dispose()
    [pscustomobject]@{ Size = $size; Png = $stream.ToArray() }
}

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
