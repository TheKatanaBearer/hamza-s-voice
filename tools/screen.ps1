# Screenshots. screen.ps1 shot [screen|window]
param([string]$Action = 'shot', [string]$What = 'screen')
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }
Import-Native
Add-Type -AssemblyName System.Drawing, System.Windows.Forms, UIAutomationClient, UIAutomationTypes
$w = [VA.Win]::Foreground()
$b = [Windows.Forms.Screen]::FromHandle($w.Handle).Bounds
if ($What -eq 'window') {
    $r = [Windows.Automation.AutomationElement]::FromHandle($w.Handle).Current.BoundingRectangle
    $b = [Drawing.Rectangle]::Intersect($b, (New-Object Drawing.Rectangle ([int]$r.X), ([int]$r.Y), ([int]$r.Width), ([int]$r.Height)))
}
$full = New-Object Drawing.Bitmap $b.Width, $b.Height
$g = [Drawing.Graphics]::FromImage($full); $g.CopyFromScreen($b.Location, [Drawing.Point]::Empty, $b.Size); $g.Dispose()
$scale = [Math]::Max(1.0, $b.Width / 1400.0)
$img = New-Object Drawing.Bitmap $full, ([int]($b.Width / $scale)), ([int]($b.Height / $scale))
$img.Save("$Workspace\screen.png", [Drawing.Imaging.ImageFormat]::Png)
Write-Text "$Workspace\screen.json" (@{ left = $b.X; top = $b.Y; scale = $scale } | ConvertTo-Json)
"Saved workspace/screen.png ($($img.Width) x $($img.Height)). Read that file to see it. Active window: $($w.Title)"
$img.Dispose(); $full.Dispose()
