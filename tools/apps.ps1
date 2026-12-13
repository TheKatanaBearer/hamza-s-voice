# Apps and windows. apps.ps1 open|close|switch|minimize|maximize|restore|list|find <name>
param([string]$Action, [string]$Name)
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }
Import-Native

. "$PSScriptRoot\lib\windows.ps1"

function Find-App($n) {
    $full = if ($Alias[$n]) { $Alias[$n] } else { $n }
    $apps = @(Get-StartApps)
    foreach ($test in { $_.Name -eq $full }, { $_.Name -like "$full*" }, { $_.Name -like "*$full*" }, { ($_.Name -replace '\W') -like "*$($full -replace '\W')*" }) {
        $m = @($apps | Where-Object $test | Sort-Object { $_.Name.Length }); if ($m) { return $m }
    }
}

if ($Action -ne 'list' -and -not $Name) { throw 'Give an app name.' }
switch ($Action) {
    'list' { Get-Windows | ForEach-Object { "$($_.Process): $($_.Title)$(if ($_.Minimized) { ' (minimized)' })" } }
    'find' { Find-App $Name | Select-Object -First 10 -ExpandProperty Name }
    'open' {
        $app = Find-App $Name | Select-Object -First 1
        if (-not $app) { throw "No installed app matches '$Name'." }
        if ($app.Name -match '(?i)uninstall|\bremove\b|reset|setup|installer') { Confirm-Action "Start '$($app.Name)'." 'apps.ps1' @($Action, $Name) }
        Start-Process explorer.exe "shell:AppsFolder\$($app.AppID)"
        "Opening $($app.Name)."
    }
    default {
        $wins = @(Find-Windows $Name)
        if (-not $wins) { throw "No open window matches '$Name'." }
        switch ($Action) {
            'switch'   { if ([VA.Win]::Focus($wins[0].Handle)) { "Switched to $($wins[0].Title)." } else { throw "Windows would not switch to $($wins[0].Title)." } }
            'minimize' { $wins | ForEach-Object { [VA.Win]::Show($_.Handle, 6) }; "Minimized $($wins.Count) window(s)." }
            'maximize' { [void][VA.Win]::Focus($wins[0].Handle); [VA.Win]::Show($wins[0].Handle, 3); "Maximized $($wins[0].Title)." }
            'restore'  { [VA.Win]::Show($wins[0].Handle, 9); "Restored $($wins[0].Title)." }
            'close'    {   # polite close: apps with unsaved work show their own save prompt
                $wins | ForEach-Object { [VA.Win]::Close($_.Handle) }; Start-Sleep -Milliseconds 1200
                $left = @([VA.Win]::List() | Where-Object { $wins.Handle -contains $_.Handle })
                if ($left) { "Asked $Name to close, but $($left.Count) window(s) are still open, probably asking about unsaved work." } else { "Closed $Name." }
            }
            default { throw 'usage: open|close|switch|minimize|maximize|restore|find <name> | list' }
        }
    }
}
