# Generates the RustySend icon (multi-size .ico + png) using GDI+.
# Recreates .github/rustysend_icon.svg: dark green rounded tile, white
# up-arrow over a tray, small green spark.
# ICO layout follows the Windows convention: BMP entries for 16-128,
# PNG only for 256 (Windows does not support PNG entries below 256).
Add-Type -AssemblyName System.Drawing

$assets = Join-Path $PSScriptRoot "assets"
New-Item -ItemType Directory -Force $assets | Out-Null

function New-RoundRect([float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
    $p = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = $r * 2
    $p.AddArc($x, $y, $d, $d, 180, 90)
    $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    return $p
}

function Get-BmpEntry([System.Drawing.Bitmap]$bmp, [int]$s) {
    $rect = New-Object System.Drawing.Rectangle(0, 0, $s, $s)
    $locked = $bmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $stride = $locked.Stride
    $buffer = New-Object byte[] ($stride * $s)
    [System.Runtime.InteropServices.Marshal]::Copy($locked.Scan0, $buffer, 0, $buffer.Length)
    $bmp.UnlockBits($locked)

    $ms = New-Object System.IO.MemoryStream
    $w = New-Object System.IO.BinaryWriter($ms)
    # BITMAPINFOHEADER
    $w.Write([UInt32]40); $w.Write([Int32]$s); $w.Write([Int32]($s * 2))
    $w.Write([UInt16]1); $w.Write([UInt16]32); $w.Write([UInt32]0)
    $w.Write([UInt32]($s * $s * 4)); $w.Write([Int32]0); $w.Write([Int32]0)
    $w.Write([UInt32]0); $w.Write([UInt32]0)
    # XOR bitmap, bottom-up BGRA
    for ($y = $s - 1; $y -ge 0; $y--) {
        $row = $y * $stride
        for ($x = 0; $x -lt $s; $x++) {
            $i = $row + $x * 4
            $w.Write($buffer[$i]); $w.Write($buffer[$i + 1])
            $w.Write($buffer[$i + 2]); $w.Write($buffer[$i + 3])
        }
    }
    # AND mask, 1bpp padded to 32 bits per row (alpha channel is used)
    $maskRow = [int]([math]::Ceiling($s / 32.0) * 4)
    $w.Write((New-Object byte[] ($maskRow * $s)))
    $w.Flush()
    return $ms.ToArray()
}

$size = 256
$bmp = New-Object System.Drawing.Bitmap($size, $size)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
$g.Clear([System.Drawing.Color]::Transparent)

# Tile background
$tileRect = New-Object System.Drawing.Rectangle(10, 10, 236, 236)
$tile = New-RoundRect 10 10 236 236 62
$bg = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
    $tileRect,
    [System.Drawing.Color]::FromArgb(255, 7, 19, 14),
    [System.Drawing.Color]::FromArgb(255, 12, 59, 39),
    45)
$g.FillPath($bg, $tile)

# Green halo
$haloPath = New-Object System.Drawing.Drawing2D.GraphicsPath
$haloPath.AddEllipse(24, 10, 208, 208)
$halo = New-Object System.Drawing.Drawing2D.PathGradientBrush($haloPath)
$halo.CenterColor = [System.Drawing.Color]::FromArgb(76, 25, 214, 143)
$halo.SurroundColors = @([System.Drawing.Color]::FromArgb(0, 7, 19, 14))
$halo.CenterPoint = New-Object System.Drawing.PointF(128, 114)
$g.FillPath($halo, $haloPath)

# Tile border (white 14%)
$border = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(36, 255, 255, 255), 2.4)
$g.DrawPath($border, $tile)

# Glyph gradient (white -> mint, vertical)
$glyphRect = New-Object System.Drawing.Rectangle(0, 66, 256, 114)
$glyph = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
    $glyphRect,
    [System.Drawing.Color]::White,
    [System.Drawing.Color]::FromArgb(255, 216, 255, 238),
    90)

# Tray
$tray = New-Object System.Drawing.Drawing2D.GraphicsPath
$pts = @(
    @(83, 161), @(173, 161), @(182, 152), @(182, 133), @(163, 133),
    @(163, 142), @(92, 142), @(92, 133), @(73, 133), @(73, 152)
)
$tray.AddPolygon([System.Drawing.PointF[]]($pts | ForEach-Object { New-Object System.Drawing.PointF($_[0], $_[1]) }))
$g.FillPath($glyph, $tray)

# Arrow
$pen = New-Object System.Drawing.Pen($glyph, 16.6)
$pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
$pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
$pen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
$g.DrawLine($pen, 128, 147, 128, 71)
$g.DrawLine($pen, 97, 102, 128, 71)
$g.DrawLine($pen, 159, 102, 128, 71)

# Spark
$sparkPath = New-Object System.Drawing.Drawing2D.GraphicsPath
$sparkPts = @(
    @(180, 43), @(184, 53), @(194, 57), @(184, 61),
    @(180, 71), @(176, 61), @(166, 57), @(176, 53)
)
$sparkPath.AddPolygon([System.Drawing.PointF[]]($sparkPts | ForEach-Object { New-Object System.Drawing.PointF($_[0], $_[1]) }))
$sparkBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
    (New-Object System.Drawing.Rectangle(166, 43, 28, 28)),
    [System.Drawing.Color]::FromArgb(255, 62, 230, 165),
    [System.Drawing.Color]::FromArgb(255, 140, 255, 212),
    45)
$g.FillPath($sparkBrush, $sparkPath)
$g.Dispose()

$sizes = 16, 24, 32, 48, 64, 128, 256
$entries = @()
foreach ($s in $sizes) {
    $small = New-Object System.Drawing.Bitmap($s, $s)
    $sg = [System.Drawing.Graphics]::FromImage($small)
    $sg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $sg.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $sg.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $sg.Clear([System.Drawing.Color]::Transparent)
    $sg.DrawImage($bmp, 0, 0, $s, $s)
    $sg.Dispose()
    if ($s -ge 256) {
        $ms = New-Object System.IO.MemoryStream
        $small.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
        $entries += , @($s, $ms.ToArray())
    } else {
        $entries += , @($s, (Get-BmpEntry $small $s))
    }
    $small.Dispose()
}
$bmp.Save((Join-Path $assets "rustysend.png"), [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()

$out = New-Object System.IO.MemoryStream
$bw = New-Object System.IO.BinaryWriter($out)
$bw.Write([UInt16]0)
$bw.Write([UInt16]1)
$bw.Write([UInt16]$entries.Count)
$offset = 6 + 16 * $entries.Count
foreach ($entry in $entries) {
    $s = $entry[0]
    $data = $entry[1]
    $dim = if ($s -ge 256) { 0 } else { $s }
    $bw.Write([Byte]$dim)
    $bw.Write([Byte]$dim)
    $bw.Write([Byte]0)
    $bw.Write([Byte]0)
    $bw.Write([UInt16]1)
    $bw.Write([UInt16]32)
    $bw.Write([UInt32]$data.Length)
    $bw.Write([UInt32]$offset)
    $offset += $data.Length
}
foreach ($entry in $entries) { $bw.Write([Byte[]]$entry[1]) }
$bw.Flush()
[System.IO.File]::WriteAllBytes((Join-Path $assets "rustysend.ico"), $out.ToArray())
$bw.Dispose()

$ico = New-Object System.Drawing.Icon((Join-Path $assets "rustysend.ico"))
Write-Output ("OK: rustysend.ico {0}x{1}, {2} entries, png {3} bytes" -f $ico.Width, $ico.Height, $entries.Count, (Get-Item (Join-Path $assets "rustysend.png")).Length)
