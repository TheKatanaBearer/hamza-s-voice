# Keyboard and mouse. input.ps1 type|keys|click|rightclick|doubleclick|controls|clickat|scroll|target ...
param([string]$Action, [string]$A, [string]$B, [string]$C, [string]$Hwnd, [string]$Window)
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }
if (-not $A -and $args) { $A = "$($args[0])" }   # PowerShell files values like -10 under $args
. "$PSScriptRoot\lib\input.ps1"
. "$PSScriptRoot\lib\windows.ps1"

$AE = [Windows.Automation.AutomationElement]
if ($Hwnd) { Set-ApprovedTarget $Hwnd } elseif ($Window) { Set-NamedTarget $Window }
$t = Get-Target
$where = if ($t.Title) { "'$($t.Title)'" } else { 'the active window' }

function Gate($Why, $What) {
    if ($Why) { Confirm-Action "$What in $where, because $Why." 'input.ps1' @($Action, $A, $B, $C, [int64]$t.Handle) }
}

function Get-Controls {
    $types = 'Button','Hyperlink','MenuItem','TabItem','CheckBox','RadioButton','ListItem','TreeItem','ComboBox','Edit','SplitButton','DataItem'
    $conds = $types | ForEach-Object { New-Object Windows.Automation.PropertyCondition $AE::ControlTypeProperty, ([Windows.Automation.ControlType]::$_) }
    $cond = New-Object Windows.Automation.OrCondition ([Windows.Automation.Condition[]]$conds)
    $cr = New-Object Windows.Automation.CacheRequest
    foreach ($p in $AE::NameProperty, $AE::ControlTypeProperty, $AE::BoundingRectangleProperty, $AE::IsOffscreenProperty, $AE::IsEnabledProperty) { $cr.Add($p) }
    $scope = $cr.Activate()
    try { $all = $AE::FromHandle($t.Handle).FindAll('Descendants', $cond) } finally { $scope.Dispose() }
    foreach ($e in $all) {
        $c = $e.Cached
        if ($c.Name -and -not $c.IsOffscreen -and -not $c.BoundingRectangle.IsEmpty) {
            [pscustomobject]@{ Name = $c.Name; Type = $c.ControlType.ProgrammaticName -replace '^ControlType\.'; Enabled = $c.IsEnabled; Rect = $c.BoundingRectangle; El = $e }
        }
    }
}

switch ($Action) {
    'target' { "Active window: $($t.Title) [$($t.Process)]; focused: $($t.Focus) ($($t.FocusType))" }
    'type' {
        $text = $A -replace '\\n', "`n"
        Gate (Get-TypeRisk $t $text) "Type: $text"
        [VA.Keys]::Type($text); "Typed $($text.Length) characters into $where."
    }
    'keys' {
        Gate (Get-KeyRisk $t $A) "Press $A"
        Send-Combo $A; "Pressed $A in $where."
    }
    'controls' {
        $list = @(Get-Controls | Where-Object { -not $A -or $_.Name -like "*$A*" })
        "Controls in ${where}:"
        $list | Select-Object -First 120 | ForEach-Object { "$($_.Type): $($_.Name -replace '\s+', ' ')" }
        if (-not $list) { 'None found. Use screen.ps1 shot, then clickat.' }
    }
    { $_ -in 'click', 'rightclick', 'doubleclick' } {
        $list = @(Get-Controls | Where-Object Enabled)
        $m = $list | Where-Object { $_.Name -eq $A } | Select-Object -First 1
        if (-not $m) { $m = $list | Where-Object { $_.Name -like "$A*" } | Select-Object -First 1 }
        if (-not $m) { $m = $list | Where-Object { $_.Name -like "*$A*" } | Select-Object -First 1 }
        if (-not $m) { throw "No control named '$A' in $where. Try: controls, or a screenshot and clickat." }
        $why = if (Test-Terminal $t) { 'it is in a command window or launcher' } elseif ($m.Name -match $RiskyName) { 'that button may do something that cannot be undone' }
        Gate $why "$Action the $($m.Type) '$($m.Name)'"
        $p = $null
        if ($Action -eq 'click' -and $m.Type -notin 'Edit', 'ListItem', 'TreeItem', 'DataItem' -and $m.El.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke() }
        else {
            $r = $m.Rect
            [VA.Keys]::Click([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2), ($Action -eq 'rightclick'), $(if ($Action -eq 'doubleclick') { 2 } else { 1 }))
        }
        "$Action on $($m.Type) '$($m.Name)' in $where."
    }
    'clickat' {   # A,B = pixel position in the last screenshot; C = left|right|double
        $s = Read-Json "$Workspace\screen.json"
        $x = [int]($s.left + [double]$A * $s.scale); $y = [int]($s.top + [double]$B * $s.scale)
        $n = ''
        try { $n = $AE::FromPoint((New-Object Windows.Point $x, $y)).Current.Name } catch {}
        $why = if (Test-Terminal $t) { 'it is in a command window' } elseif ($n -match $RiskyName -and $n.Length -lt 80) { 'that button may do something that cannot be undone' }
        Gate $why "Click '$n' at $A, $B"
        [VA.Keys]::Click($x, $y, ($C -eq 'right'), $(if ($C -eq 'double') { 2 } else { 1 }))
        "Clicked at $A, $B$(if ($n) { " on '$n'" }). Take another screenshot to check the result."
    }
    'scroll' {    # A = up|down, B = notches
        $n = if ($B) { [int]$B } else { 5 }
        [VA.Keys]::Scroll($(if ($A -eq 'up') { $n } else { -$n })); "Scrolled $A."
    }
    default { 'usage: type <text> | keys <combo> | click|rightclick|doubleclick <name> | controls [filter] | clickat <x> <y> [left|right|double] | scroll up|down [n] | target' }
}
