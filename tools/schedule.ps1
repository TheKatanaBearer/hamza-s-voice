# Recurring automations run by claude -p. schedule.ps1 create <name> <when> <HH:mm> <prompt> | list | last <name> | run <name> | remove <name>
# <when>: daily, weekdays, weekends, or days such as "Monday,Thursday"
param([string]$Action, [string]$Name, [string]$When, [string]$Time, [string]$Prompt)
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }
$dir = "$State\automations"; New-Item -ItemType Directory -Force $dir | Out-Null
$id = ($Name.ToLower() -replace '[^a-z0-9]+', '-').Trim('-')
$f = "$dir\$id.json"
if ($Action -in 'create', 'last', 'run', 'remove' -and (-not $id -or ($Action -ne 'create' -and -not (Test-Path $f)))) { throw "No automation called '$Name'. Use: list." }
switch ($Action) {
    'create' {
        if (-not $Prompt) { throw 'usage: create <name> <daily|weekdays|weekends|Monday,...> <HH:mm> <prompt>' }
        $at = [datetime]::ParseExact($Time, [string[]]('HH:mm', 'H:mm'), [Globalization.CultureInfo]::InvariantCulture, 'None')
        if (Test-Path $f) { Confirm-Action "Replace the existing automation '$Name' with: $When at $Time, $Prompt" 'schedule.ps1' @($Action, $Name, $When, $Time, $Prompt) }
        $tr = switch ($When.ToLower()) {
            'daily'    { New-ScheduledTaskTrigger -Daily -At $at }
            'weekdays' { New-ScheduledTaskTrigger -Weekly -At $at -DaysOfWeek Monday, Tuesday, Wednesday, Thursday, Friday }
            'weekends' { New-ScheduledTaskTrigger -Weekly -At $at -DaysOfWeek Saturday, Sunday }
            default    { New-ScheduledTaskTrigger -Weekly -At $at -DaysOfWeek ([DayOfWeek[]]($When -split '\s*,\s*')) }
        }
        Register-VoiceTask "Auto-$id" $tr 'run-automation.ps1' $id
        Write-Text $f ([ordered]@{ id = $id; name = $Name; when = $When; time = $Time; prompt = $Prompt } | ConvertTo-Json)
        "Automation '$Name' will run $When at ${Time}: $Prompt"
    }
    'list' {
        $all = @(Get-ChildItem $dir -Filter *.json | ForEach-Object { Read-Json $_.FullName })
        if (-not $all) { 'No automations.' }
        $all | ForEach-Object { "$($_.name): $($_.when) at $($_.time). $($_.prompt)" }
    }
    'last' {
        $o = Get-ChildItem "$Workspace\automations" -Filter "$id *.md" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if ($o) { "Run at $($o.LastWriteTime):"; [IO.File]::ReadAllText($o.FullName) } else { 'It has not run yet.' }
    }
    'run' { Start-ScheduledTask -TaskPath '\ClaudeVoice\' -TaskName "Auto-$id"; "Started '$Name'. It will speak when it is finished." }
    'remove' {
        Confirm-Action "Delete the automation '$Name'." 'schedule.ps1' @($Action, $Name)
        Unregister-ScheduledTask -TaskPath '\ClaudeVoice\' -TaskName "Auto-$id" -Confirm:$false
        Remove-Item $f; "Deleted the automation '$Name'."
    }
    default { 'usage: create <name> <daily|weekdays|weekends|Monday,...> <HH:mm> <prompt> | list | last <name> | run <name> | remove <name>' }
}
