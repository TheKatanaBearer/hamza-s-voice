# Run by Task Scheduler when a reminder is due.
param([string]$Id)
. "$PSScriptRoot\..\lib\common.ps1"
trap { Stop-Tool $_ }
$f = "$State\reminders\$Id.json"
$r = Read-Json $f
Remove-Item $f
try { Show-Toast 'Reminder' $r.text } catch {}
[Media.SystemSounds]::Exclamation.Play(); Start-Sleep -Milliseconds 700
Speak "Reminder: $($r.text)"
