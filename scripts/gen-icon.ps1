# Icône placeholder (phase 0) : carré arrondi quasi-noir, incision oblique,
# trois sutures. L'identité définitive s'arrête en phase design.
# Régénérer le jeu d'icônes : npm run tauri -- icon assets/icon-source.png
Add-Type -AssemblyName System.Drawing

$size = 1024
$bmp = New-Object System.Drawing.Bitmap($size, $size)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias

# Carré arrondi plein cadre, coins transparents.
$r = 180
$fond = New-Object System.Drawing.Drawing2D.GraphicsPath
$fond.AddArc(0, 0, $r * 2, $r * 2, 180, 90)
$fond.AddArc($size - $r * 2, 0, $r * 2, $r * 2, 270, 90)
$fond.AddArc($size - $r * 2, $size - $r * 2, $r * 2, $r * 2, 0, 90)
$fond.AddArc(0, $size - $r * 2, $r * 2, $r * 2, 90, 90)
$fond.CloseFigure()
$g.FillPath((New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 15, 16, 18))), $fond)

# L'incision : un trait oblique net, du bas-gauche au haut-droit.
$encre = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(255, 232, 233, 236), 34)
$encre.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
$encre.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
$g.DrawLine($encre, 300, 724, 724, 300)

# Trois sutures perpendiculaires, en retrait.
$fil = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(255, 93, 96, 104), 22)
$fil.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
$fil.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
foreach ($t in 0.28, 0.5, 0.72) {
    $cx = 300 + 424 * $t
    $cy = 724 - 424 * $t
    $g.DrawLine($fil, $cx - 58, $cy - 58, $cx + 58, $cy + 58)
}

$g.Dispose()
New-Item -ItemType Directory -Force (Join-Path $PSScriptRoot "..\assets") | Out-Null
$out = Join-Path $PSScriptRoot "..\assets\icon-source.png"
$bmp.Save($out, [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
Write-Output "écrit : $out"
