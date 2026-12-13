# Media. media.ps1 playpause|next|previous|stop | now | folder [path] [shuffle]
param([string]$Action, [string]$A, [string]$B)
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }

# What media apps report as playing right now (the same source as the Windows volume flyout).
function Get-Playing([switch]$Pause) {
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $mgr = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime]
    $as = [WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
    $await = { param($op, $type) $k = $as.MakeGenericMethod($type).Invoke($null, @($op)); if ($k.Wait(4000)) { $k.Result } }
    foreach ($x in (& $await $mgr::RequestAsync() $mgr).GetSessions()) {
        if ("$($x.GetPlaybackInfo().PlaybackStatus)" -ne 'Playing') { continue }
        if ($Pause) { [void](& $await $x.TryPauseAsync() ([bool])) }
        $i = & $await $x.TryGetMediaPropertiesAsync() ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])
        if ($i.Title) { "$($i.Title)$(if ($i.Artist) { " by $($i.Artist)" })" } else { 'untitled' }
    }
}

$keys = @{ playpause = 0xB3; next = 0xB0; previous = 0xB1 }
if ($keys.ContainsKey($Action)) { Import-Native; [VA.Keys]::Chord([uint16[]]@($keys[$Action])); "Sent $Action." }
elseif ($Action -in 'pause', 'stop') { $n = @(Get-Playing -Pause); if ($n) { "Paused: $($n -join '; ')" } else { 'Nothing is playing.' } }
elseif ($Action -eq 'play') { $n = @(Get-Playing); if ($n) { "Already playing: $($n -join '; ')" } else { Import-Native; [VA.Keys]::Chord([uint16[]]@(0xB3)); 'Sent play.' } }
elseif ($Action -eq 'now') { $n = @(Get-Playing); if ($n) { "Playing: $($n -join '; ')" } else { 'Nothing is playing.' } }
elseif ($Action -eq 'folder') {
    $p = if ($A) { $A } else { [Environment]::GetFolderPath('MyMusic') }
    $f = @(Get-ChildItem -LiteralPath $p -Recurse -File | Where-Object { $_.Extension -match '^\.(mp3|m4a|flac|wav|wma|aac|ogg)$' } | Sort-Object FullName)
    if (-not $f) { throw "No music files in $p." }
    if ($B -eq 'shuffle') { $f = @($f | Get-Random -Count $f.Count) }
    # Media Player is sandboxed and cannot open files listed in a playlist, so hand it the songs themselves.
    if ($f.Count -gt 300) { $f = $f[0..299] }
    Import-Native
    [VA.StoreApp]::Open('Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic', [string[]]$f.FullName)
    foreach ($try in 1..12) { Start-Sleep 1; $now = @(Get-Playing); if ($now) { break } }
    if ($now) { "Playing $($f.Count) track(s) from $p. Now: $($now -join '; ')" }
    else { throw "Media Player was opened, but nothing started playing within 12 seconds." }
}
else { 'usage: play | pause | next | previous | now | folder [path] [shuffle]   (YouTube: browser.ps1 play <words>)' }
