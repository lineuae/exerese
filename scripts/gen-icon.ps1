# Icône (phase 6) : le champ sombre, une incision d'or éclairée — halo, tranche
# nette, cœur vif. La marque de l'app, lisible jusqu'à 16 px.
# Régénérer le jeu d'icônes : npm run tauri -- icon assets/icon-source.png
Add-Type -AssemblyName System.Drawing

$size = 1024
$bmp = New-Object System.Drawing.Bitmap($size, $size)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias

# Carré arrondi plein cadre, coins transparents — le champ sombre de l'app.
$r = 180
$fond = New-Object System.Drawing.Drawing2D.GraphicsPath
$fond.AddArc(0, 0, $r * 2, $r * 2, 180, 90)
$fond.AddArc($size - $r * 2, 0, $r * 2, $r * 2, 270, 90)
$fond.AddArc($size - $r * 2, $size - $r * 2, $r * 2, $r * 2, 0, 90)
$fond.AddArc(0, $size - $r * 2, $r * 2, $r * 2, 90, 90)
$fond.CloseFigure()
$g.FillPath((New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 15, 16, 18))), $fond)

# L'incision, du bas-gauche au haut-droit. Trois passes, la plus large la plus pâle :
# le halo de la scialytique, la tranche d'or, puis le cœur vif au centre.
$x1 = 296; $y1 = 728; $x2 = 728; $y2 = 296
function New-Incision([int]$largeur, [int]$a, [int]$rc, [int]$gc, [int]$bc) {
    $pen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb($a, $rc, $gc, $bc), $largeur)
    $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen
}

# Halo : un dégradé de passes larges et pâles vers étroites, pour une chute
# continue sans anneaux visibles.
foreach ($p in @(@(168, 12), @(146, 16), @(124, 21), @(104, 27), @(86, 35), @(70, 46), @(56, 60))) {
    $g.DrawLine((New-Incision $p[0] $p[1] 217 164 65), $x1, $y1, $x2, $y2)
}
$g.DrawLine((New-Incision 44 255 217 164 65), $x1, $y1, $x2, $y2)   # la tranche (#d9a441)
$g.DrawLine((New-Incision 15 255 236 192 105), $x1, $y1, $x2, $y2)  # le cœur vif (#ecc069)

$g.Dispose()
New-Item -ItemType Directory -Force (Join-Path $PSScriptRoot "..\assets") | Out-Null
$out = Join-Path $PSScriptRoot "..\assets\icon-source.png"
$bmp.Save($out, [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
Write-Output "écrit : $out"
