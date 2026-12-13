# Shared by every tool: paths, output encoding and the confirmation gate.
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
$Root      = Split-Path (Split-Path $PSScriptRoot)
$State     = Join-Path $Root 'state'
$Workspace = Join-Path $Root 'workspace'
$Utf8      = New-Object System.Text.UTF8Encoding $false
function Stop-Tool($e) { "ERROR: $($e.Exception.Message)"; exit 1 }

function Import-Native { Add-Type -Path "$Root\bin\VoiceNative.dll"; [VA.Win]::DpiAware() }

function Write-Text($Path, $Text) { [IO.File]::WriteAllText($Path, $Text, $Utf8) }
function Read-Json($Path) { [IO.File]::ReadAllText($Path) | ConvertFrom-Json }

function Get-ActionHash($Tool, $ToolArgs) {
    $bytes = [Text.Encoding]::UTF8.GetBytes((@($Tool) + @($ToolArgs)) -join [char]0)
    [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($bytes)).Replace('-', '')
}

# Returns normally only if the user has just said "yes" to this exact command.
# Otherwise it queues the command and exits. assistant.py reads the queue, asks aloud,
# and after a spoken yes writes state\approved\<hash> and runs the command itself.
# Claude cannot write to state\, so it cannot approve its own requests.
function Confirm-Action($Description, $Tool, $ToolArgs) {
    $ToolArgs = @($ToolArgs | ForEach-Object { "$_" })
    $hash = Get-ActionHash $Tool $ToolArgs
    $ok = "$State\approved\$hash"
    if (Test-Path -LiteralPath $ok) {
        $fresh = ((Get-Date) - (Get-Item -LiteralPath $ok).LastWriteTime).TotalSeconds -lt 60
        Remove-Item -LiteralPath $ok
        if ($fresh) { return }
    }
    if ($env:VOICE_UNATTENDED) {
        "REFUSED: this needs a spoken yes and nobody is present. Not done: $Description"; exit 3
    }
    if (-not $env:VOICE_SESSION) {
        "REFUSED: this needs a spoken yes, which only works inside the voice assistant (start.cmd). Not done: $Description"; exit 3
    }
    New-Item -ItemType Directory -Force "$State\pending" | Out-Null
    $item = [ordered]@{ description = $Description; tool = $Tool; args = $ToolArgs; hash = $hash }
    Write-Text "$State\pending\$((Get-Date).Ticks).json" ($item | ConvertTo-Json -Depth 4)
    "QUEUED, NOT DONE YET. The assistant will now ask the user aloud: $Description"
    exit 0
}

function Join-Args($Items) { (@($Items) | Where-Object { $_ -ne $null }) -join ' ' }

function Show-Toast($Title, $Body) {
    [void][Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
    [void][Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime]
    $x = New-Object Windows.Data.Xml.Dom.XmlDocument
    $x.LoadXml("<toast><visual><binding template='ToastGeneric'><text>$([Security.SecurityElement]::Escape($Title))</text><text>$([Security.SecurityElement]::Escape($Body))</text></binding></visual></toast>")
    $app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
    [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app).Show((New-Object Windows.UI.Notifications.ToastNotification $x))
}

function Speak($Text) {
    # The assistant's own voice; Windows' built-in one only if that fails.
    $old = $OutputEncoding; $OutputEncoding = $Utf8; $ErrorActionPreference = 'Continue'
    $Text | & "$Root\.venv\Scripts\python.exe" "$Root\speak.py" 2>$null | Out-Null
    $ok = $LASTEXITCODE -eq 0; $OutputEncoding = $old
    if ($ok) { return }
    $v = New-Object -ComObject SAPI.SpVoice
    [void]$v.Speak($Text)
}

# Registers a task for the current user that runs an internal script with no window.
function Register-VoiceTask($Name, $Trigger, $Script, $Id, [switch]$Expire) {
    $a = New-ScheduledTaskAction -Execute "$env:WINDIR\System32\conhost.exe" -Argument "--headless powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$Root\tools\internal\$Script`" $Id" -WorkingDirectory $Root
    $s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Minutes 30)
    if ($Expire) { $s.DeleteExpiredTaskAfter = 'PT1H' }
    Register-ScheduledTask -TaskPath '\ClaudeVoice\' -TaskName $Name -Action $a -Trigger $Trigger -Settings $s -Force | Out-Null
}
