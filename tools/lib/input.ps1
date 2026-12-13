# Keyboard/mouse building blocks, and the rules for which input needs a spoken yes.
Import-Native
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase

$RiskyName = '(?i)\b(send|reply|post|publish|tweet|share|submit|delete|remove|erase|discard|clear|empty|uninstall|install|update|upgrade|buy|pay|payment|purchase|order|checkout|check out|subscribe|donate|transfer|format|reset|restore|shut ?down|restart|replace|overwrite|confirm|merge|unfriend|block)\b|don.t save|^\W*(yes|ok|allow|run|accept|agree|continue|apply|finish|next)\b'
$Terminals  = '^(cmd|powershell|pwsh|WindowsTerminal|OpenConsole|conhost|mintty|bash|wsl|ubuntu|regedit|mmc|python|node|putty)$'
$Messaging  = '(?i)whatsapp|messenger|telegram|discord|slack|teams|outlook|gmail|mail|signal|skype|instagram|facebook|linkedin|twitter|\bX\b|chatgpt|checkout|payment|zoom'

function Get-Target {
    $w = [VA.Win]::Foreground()
    $p = (Get-Process -Id $w.Pid -ErrorAction SilentlyContinue).ProcessName
    $name = ''; $type = ''
    try {
        $f = [Windows.Automation.AutomationElement]::FocusedElement.Current
        $name = $f.Name; $type = $f.ControlType.ProgrammaticName -replace '^ControlType\.'
    } catch {}
    [pscustomobject]@{ Handle = $w.Handle; Title = $w.Title; Class = $w.Class; Process = $p; Focus = $name; FocusType = $type }
}

function Test-Terminal($t) {
    $t.Process -match $Terminals -or $t.Focus -match '(?i)terminal' -or ($t.Class -eq '#32770' -and $t.Title -eq 'Run') -or
    ($t.Process -match '^(SearchHost|StartMenuExperienceHost|SearchApp)$')
}

# Why this key press needs a yes, or $null if it does not.
function Get-KeyRisk($t, $Combo) {
    $k = $Combo.ToLower()
    if (Test-Terminal $t) { return 'it goes to a command window or launcher' }
    if ($k -match '(^|\+)enter$') {
        if ($k -match 'ctrl|alt') { return 'that shortcut usually sends or submits' }
        if ($t.Title -match $Messaging -or $t.Process -match $Messaging) { return 'it may send a message or submit a form' }
    }
    if ($k -match '^(enter|space)$') {
        if ($t.Class -eq '#32770') { return 'it answers a dialog box' }
        if ($t.FocusType -match 'Button|Hyperlink|MenuItem' -and $t.Focus -match $RiskyName) { return "it presses '$($t.Focus)'" }
    }
    if ($t.Class -eq '#32770' -and $k -match '^(alt\+)?[a-z]$') { return 'it answers a dialog box' }
    if ($k -match '(^|\+)(delete|del)$' -and ($t.FocusType -notmatch 'Edit|Document' -or $k -match 'shift')) { return 'it may delete something' }
    if ($k -match '^(ctrl|win)\+d$' -and $t.Process -eq 'explorer') { return 'it may delete something' }
    if ($k -match '^win\+(x|l)$' -or $k -eq 'ctrl+alt+delete') { return 'it controls Windows itself' }
    $null
}

function Get-TypeRisk($t, $Text) {
    if (Test-Terminal $t) { return 'it goes to a command window or launcher' }
    if ($Text -match '\n') { return Get-KeyRisk $t 'enter' }
    $null
}

$VK = @{ ctrl=0x11; control=0x11; shift=0x10; alt=0x12; win=0x5B; windows=0x5B; enter=0x0D; return=0x0D; tab=0x09; esc=0x1B; escape=0x1B
    space=0x20; backspace=0x08; delete=0x2E; del=0x2E; insert=0x2D; home=0x24; end=0x23; pageup=0x21; pagedown=0x22
    left=0x25; up=0x26; right=0x27; down=0x28; printscreen=0x2C; capslock=0x14; plus=0xBB; minus=0xBD; comma=0xBC; period=0xBE
    slash=0xBF; semicolon=0xBA; quote=0xDE; backquote=0xC0; '['=0xDB; ']'=0xDD; '\'=0xDC; '='=0xBB; '-'=0xBD; ','=0xBC; '.'=0xBE; '/'=0xBF }

function Send-Combo($Combo) {
    $codes = foreach ($p in $Combo.ToLower() -split '\+') {
        $p = $p.Trim()
        if ($VK.ContainsKey($p)) { [uint16]$VK[$p] }
        elseif ($p -match '^[a-z0-9]$') { [uint16][char]$p.ToUpper() }
        elseif ($p -match '^f([1-9]|1[0-2])$') { [uint16](0x6F + [int]$Matches[1]) }
        else { throw "Unknown key '$p'. Example: ctrl+shift+t, alt+tab, f5, enter." }
    }
    [VA.Keys]::Chord([uint16[]]@($codes))
}

# Re-focus the window an approved action was meant for; never act on a different one.
function Set-ApprovedTarget($Hwnd) {
    if (-not [VA.Win]::Focus([IntPtr][int64]$Hwnd)) { throw 'The target window is gone or could not be focused, so nothing was done.' }
    Start-Sleep -Milliseconds 200
}
