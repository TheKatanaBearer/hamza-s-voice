# Reminders and timers. remind.ps1 in <minutes> <text> | at "<yyyy-MM-dd HH:mm>" <text> | list | cancel <id|words>
param([string]$Action, [string]$When, [string]$Text)
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }
$dir = "$State\reminders"; New-Item -ItemType Directory -Force $dir | Out-Null
function Get-Reminders { Get-ChildItem $dir -Filter *.json | ForEach-Object { Read-Json $_.FullName } | Sort-Object when }
switch ($Action) {
    { $_ -in 'in', 'at' } {
        if (-not $Text) { throw 'What should the reminder say?' }
        $inv = [Globalization.CultureInfo]::InvariantCulture
        $at = if ($Action -eq 'in') { (Get-Date).AddSeconds([double]::Parse($When, $inv) * 60) } else { [datetime]::Parse($When, $inv) }
        if ($at -le (Get-Date)) { throw "That time has already passed: $at" }
        $id = [guid]::NewGuid().ToString('N').Substring(0, 8)
        Write-Text "$dir\$id.json" (@{ id = $id; when = $at.ToString('s'); text = $Text } | ConvertTo-Json)
        $tr = New-ScheduledTaskTrigger -Once -At $at
        $tr.StartBoundary = $at.ToString('s'); $tr.EndBoundary = $at.AddDays(1).ToString('s')
        Register-VoiceTask "Reminder-$id" $tr 'notify.ps1' $id -Expire
        "Reminder set for $($at.ToString('dddd d MMMM, HH:mm:ss')): $Text"
    }
    'list' { $r = @(Get-Reminders); if (-not $r) { 'No reminders.' }; $r | ForEach-Object { "$($_.id)  $($_.when)  $($_.text)" } }
    'cancel' {
        $m = @(Get-Reminders | Where-Object { $When -and ($_.id -eq $When -or $_.text -like "*$When*") })
        if ($m.Count -ne 1) { throw "$($m.Count) reminders match. Use: list, then cancel <id>." }
        Unregister-ScheduledTask -TaskPath '\ClaudeVoice\' -TaskName "Reminder-$($m[0].id)" -Confirm:$false -ErrorAction SilentlyContinue
        Remove-Item "$dir\$($m[0].id).json"; "Cancelled: $($m[0].text)"
    }
    default { 'usage: in <minutes> <text> | at "<yyyy-MM-dd HH:mm>" <text> | list | cancel <id|words>' }
}
