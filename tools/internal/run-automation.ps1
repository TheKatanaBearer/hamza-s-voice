# Run by Task Scheduler: one unattended claude -p run. Anything needing a yes is refused.
param([string]$Id)
. "$PSScriptRoot\..\lib\common.ps1"
trap { Stop-Tool $_ }
$a = Read-Json "$State\automations\$Id.json"
$cfg = Read-Json "$Root\config.json"
$env:VOICE_UNATTENDED = '1'
$env:VOICE_SESSION = ''
$env:MSYS_NO_PATHCONV = '1'
Set-Location $Root
$OutputEncoding = $Utf8
$notes = if (Test-Path "$State\notes.md") { [IO.File]::ReadAllText("$State\notes.md") }
$p = "This is the scheduled automation '$($a.name)', running unattended at $(Get-Date -Format 'dddd d MMMM yyyy HH:mm'). Your answer is read aloud.`nWhat you know about the user:`n$notes`n`nTask: $($a.prompt)"
$ErrorActionPreference = 'Continue'
$claude = (Get-Command claude -ErrorAction SilentlyContinue | Select-Object -First 1).Source
if (-not $claude) { $claude = "$env:USERPROFILE\.local\bin\claude.exe" }
$out = ($p | & $claude -p --model $cfg.model --setting-sources project --strict-mcp-config --disable-slash-commands --permission-mode dontAsk --tools 'Bash,Read,Write,Edit,WebSearch,WebFetch' --append-system-prompt-file "$Root\assistant-prompt.md" 2>&1 | ForEach-Object { "$_" }) -join "`n"
if ($LASTEXITCODE) { $out = "The automation $($a.name) failed. $out" }
New-Item -ItemType Directory -Force "$Workspace\automations" | Out-Null
Write-Text "$Workspace\automations\$Id $(Get-Date -Format 'yyyy-MM-dd HHmm').md" $out
try { Show-Toast $a.name $out.Substring(0, [Math]::Min(200, $out.Length)) } catch {}
Speak $out
