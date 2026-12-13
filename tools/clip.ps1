# Clipboard. clip.ps1 read | set <text> | copy | paste [text]
param([string]$Action, [string]$Text, [string]$Hwnd, [string]$Window)
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }
if (-not $Text -and $args) { $Text = "$($args[0])" }   # PowerShell files values like -10 under $args
switch ($Action) {
    'read' {
        $t = Get-Clipboard -Raw
        if ($t) { $t }
        elseif ($f = Get-Clipboard -Format FileDropList) { "Files: $($f.FullName -join ', ')" }
        elseif (Get-Clipboard -Format Image) { 'The clipboard holds an image.' }
        else { 'The clipboard is empty.' }
    }
    'set' { Set-Clipboard ($Text -replace '\\n', "`r`n"); 'On the clipboard.' }
    'copy' {
        . "$PSScriptRoot\lib\input.ps1"
        . "$PSScriptRoot\lib\windows.ps1"
        if ($Window -and -not $Hwnd) { Set-NamedTarget $Window }
        if (Test-Terminal (Get-Target)) { throw 'The active window is a terminal, where Ctrl+C would stop the program.' }
        $before = [VA.Win]::GetClipboardSequenceNumber()
        Send-Combo 'ctrl+c'; Start-Sleep -Milliseconds 400
        if ([VA.Win]::GetClipboardSequenceNumber() -eq $before) { throw 'Nothing was copied. Is something selected?' }
        "Copied: $(Get-Clipboard -Raw)"
    }
    'paste' {
        . "$PSScriptRoot\lib\input.ps1"
        . "$PSScriptRoot\lib\windows.ps1"
        if ($Window -and -not $Hwnd) { Set-NamedTarget $Window }
        if ($Hwnd) { Set-ApprovedTarget $Hwnd }
        $t = Get-Target
        $body = if ($Text) { $Text -replace '\\n', "`r`n" } else { Get-Clipboard -Raw }
        if (Test-Terminal $t) { Confirm-Action "Paste into '$($t.Title)': $body" 'clip.ps1' @($Action, $body, [int64]$t.Handle) }
        if ($Text) { Set-Clipboard $body }
        Send-Combo 'ctrl+v'; "Pasted into '$($t.Title)'."
    }
    default { 'usage: read | set <text> | copy | paste [text]' }
}
