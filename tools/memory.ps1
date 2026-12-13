# Long-term notes, loaded into every session. memory.ps1 add <fact> | list | forget <words>
param([string]$Action, [string]$Text)
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }
$f = "$State\notes.md"
$lines = @(if (Test-Path $f) { [IO.File]::ReadAllLines($f) | Where-Object { $_ } })
switch ($Action) {
    'add' {
        $t = ($Text -replace '\s+', ' ').Trim(); if (-not $t) { throw 'Nothing to remember.' }
        [IO.File]::AppendAllText($f, "- $t ($(Get-Date -Format yyyy-MM-dd))`r`n", $Utf8); "Remembered: $t"
    }
    'list' { if ($lines) { $lines } else { 'No notes yet.' } }
    'forget' {
        $m = @($lines | Where-Object { $Text -and $_ -like "*$Text*" }); if (-not $m) { throw "No note contains '$Text'." }
        Confirm-Action "Forget $($m.Count) note(s): $($m -join ' ')" 'memory.ps1' @($Action, $Text)
        Write-Text $f ((@($lines | Where-Object { $m -notcontains $_ }) + '') -join "`r`n"); "Forgot $($m.Count) note(s)."
    }
    default { 'usage: add <fact> | list | forget <words>' }
}
