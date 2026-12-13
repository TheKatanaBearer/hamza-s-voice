# Finding open windows by spoken name.
$Alias = @{ 'vs code' = 'Visual Studio Code'; 'vscode' = 'Visual Studio Code'; 'chrome' = 'Google Chrome'; 'edge' = 'Microsoft Edge'
    'explorer' = 'File Explorer'; 'files' = 'File Explorer'; 'terminal' = 'Terminal'; 'calc' = 'Calculator' }

function Get-Windows {
    $procs = @{}; Get-Process | ForEach-Object { $procs[$_.Id] = $_ }
    foreach ($w in [VA.Win]::List()) {
        $p = $procs[$w.Pid]
        [pscustomobject]@{ Handle = $w.Handle; Title = $w.Title; Process = $p.ProcessName; App = $p.Description; Minimized = $w.Minimized }
    }
}
function Find-Windows($n) {
    $full = if ($Alias[$n]) { $Alias[$n] } else { $n }
    $all = @(Get-Windows)
    foreach ($test in { $_.Process -eq $n -or $_.App -eq $full }, { $_.App -like "*$full*" -or $_.Process -like "*$n*" }, { $_.Title -like "*$full*" -or $_.Title -like "*$n*" }) {
        $m = @($all | Where-Object $test); if ($m) { return $m }
    }
}

# Focus the named window in the same step as the action, so another app cannot slip in between.
function Set-NamedTarget($n) {
    $w = @(Find-Windows $n)
    if (-not $w) { throw "No open window matches '$n'." }
    if (-not [VA.Win]::Focus($w[0].Handle)) { throw "Could not bring '$($w[0].Title)' to the front, so nothing was done." }
    Start-Sleep -Milliseconds 250
}
