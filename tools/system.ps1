# System controls. system.ps1 volume|mute|unmute|brightness|wifi|bluetooth|battery|usage|time|lock|sleep|shutdown|restart|cancel-shutdown
param([string]$Action, [string]$Value)
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }
if (-not $Value -and $args) { $Value = "$($args[0])" }   # PowerShell files values like -10 under $args

function Step($current) {   # "40", "+10" or "-10"
    if ($Value -notmatch '^[+-]?\d+$') { throw 'Give a number from 0 to 100, or +10 / -10.' }
    $n = if ($Value -match '^[+-]') { $current + [int]$Value } else { [int]$Value }
    [Math]::Max(0, [Math]::Min(100, $n))
}
switch ($Action) {
    'volume' {
        Import-Native
        if ($Value) { [VA.Audio]::Volume = Step ([VA.Audio]::Volume); if ([VA.Audio]::Volume) { [VA.Audio]::Mute = $false } }
        "Volume is $([VA.Audio]::Volume) percent$(if ([VA.Audio]::Mute) { ', muted' })."
    }
    'mute'   { Import-Native; [VA.Audio]::Mute = $true; 'Muted.' }
    'unmute' { Import-Native; [VA.Audio]::Mute = $false; "Unmuted, volume $([VA.Audio]::Volume) percent." }
    'brightness' {
        $cur = (Get-CimInstance -Namespace root/wmi WmiMonitorBrightness | Select-Object -First 1).CurrentBrightness
        if ($Value) {
            $cur = Step $cur
            Get-CimInstance -Namespace root/wmi WmiMonitorBrightnessMethods | Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{ Timeout = [uint32]0; Brightness = [byte]$cur } | Out-Null
        }
        "Brightness is $cur percent."
    }
    'wifi' {
        $a = Get-NetAdapter -Physical | Where-Object { $_.PhysicalMediaType -match '802.11' -or $_.Name -match 'Wi-?Fi' } | Select-Object -First 1
        if (-not $a) { 'No Wi-Fi adapter found.'; break }
        $n = Get-NetConnectionProfile -InterfaceIndex $a.ifIndex -ErrorAction SilentlyContinue
        if ($n) { "Wi-Fi is connected to $($n.Name) at $($a.LinkSpeed), internet: $($n.IPv4Connectivity)." } else { "Wi-Fi status: $($a.Status)." }
    }
    'bluetooth' {
        Add-Type -AssemblyName System.Runtime.WindowsRuntime
        [void][Windows.Devices.Radios.Radio, Windows.System.Devices, ContentType = WindowsRuntime]
        $op = [Windows.Devices.Radios.Radio]::GetRadiosAsync()
        $m = [WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
        $task = $m.MakeGenericMethod([Collections.Generic.IReadOnlyList[Windows.Devices.Radios.Radio]]).Invoke($null, @($op))
        [void]$task.Wait(5000)
        $r = $task.Result | Where-Object { $_.Kind -eq 'Bluetooth' } | Select-Object -First 1
        if ($r) { "Bluetooth is $("$($r.State)".ToLower())." } else { 'No Bluetooth radio found.' }
    }
    'battery' {
        $b = Get-CimInstance Win32_Battery | Select-Object -First 1
        if (-not $b) { 'No battery found.'; break }
        $on = (Get-CimInstance -Namespace root/wmi BatteryStatus -ErrorAction SilentlyContinue | Select-Object -First 1).PowerOnline
        $left = if (-not $on -and $b.EstimatedRunTime -and $b.EstimatedRunTime -lt 5000) { ", about $([math]::Round($b.EstimatedRunTime / 60, 1)) hours left" }
        "Battery is at $($b.EstimatedChargeRemaining) percent, $(if ($on) { 'plugged in' } else { 'on battery' })$left."
    }
    'usage' {
        $cpu = (Get-CimInstance Win32_PerfFormattedData_PerfOS_Processor -Filter "Name='_Total'").PercentProcessorTime
        $os = Get-CimInstance Win32_OperatingSystem
        "CPU $cpu percent. RAM $([math]::Round(($os.TotalVisibleMemorySize - $os.FreePhysicalMemory) / 1MB, 1)) of $([math]::Round($os.TotalVisibleMemorySize / 1MB, 1)) GB used."
        Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3' | ForEach-Object { "Drive $($_.DeviceID) $([math]::Round($_.FreeSpace / 1GB, 1)) GB free of $([math]::Round($_.Size / 1GB)) GB." }
        $top = Get-Process | Group-Object ProcessName | ForEach-Object { [pscustomobject]@{ N = $_.Name; M = ($_.Group | Measure-Object WorkingSet64 -Sum).Sum } } | Sort-Object M -Descending | Select-Object -First 5
        'Most memory: ' + (($top | ForEach-Object { "$($_.N) $([math]::Round($_.M / 1GB, 1)) GB" }) -join ', ')
    }
    'time' { Get-Date -Format 'dddd, d MMMM yyyy, HH:mm' }
    'lock' { Import-Native; [void][VA.Win]::LockWorkStation(); 'Locked.' }
    'sleep' { Add-Type -AssemblyName System.Windows.Forms; [void][Windows.Forms.Application]::SetSuspendState('Suspend', $false, $false); 'Going to sleep.' }
    { $_ -in 'shutdown', 'restart' } {
        Confirm-Action $(if ($Action -eq 'shutdown') { 'Shut down the PC. Unsaved work may be lost.' } else { 'Restart the PC. Unsaved work may be lost.' }) 'system.ps1' @($Action, $Value)
        shutdown.exe $(if ($Action -eq 'shutdown') { '/s' } else { '/r' }) /t 15
        "The PC will $Action in 15 seconds. Say cancel shutdown to stop it."
    }
    'cancel-shutdown' { shutdown.exe /a; 'Shutdown cancelled.' }
    default { 'usage: volume|brightness [0-100|+10|-10] | mute | unmute | wifi | bluetooth | battery | usage | time | lock | sleep | shutdown | restart | cancel-shutdown' }
}
