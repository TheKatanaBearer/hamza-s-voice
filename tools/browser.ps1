# Browser. browser.ps1 open <url> | google <words> | youtube <words> | play <words> | current | text <url>
param([string]$Action, [string]$A)
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }
$UA = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = 'Tls12'

function Web-Url($u) {
    if ($u -notmatch '^[a-z][a-z0-9+.-]*:') { $u = "https://$u" }
    $x = [Uri]$u
    if ($x.Scheme -notin 'http', 'https') { throw 'Only web addresses can be opened.' }
    $x.AbsoluteUri
}
# Windows PowerShell guesses Latin-1 when a page omits its charset, so decode as UTF-8 here.
function Get-Page($u) {
    $r = Invoke-WebRequest $u -UseBasicParsing -UserAgent $UA -Headers @{ 'Accept-Language' = 'en' } -TimeoutSec 20
    if ($r.Headers['Content-Type'] -match 'charset=(?!utf-?8)') { $r.Content } else { [Text.Encoding]::UTF8.GetString($r.RawContentStream.ToArray()) }
}
switch ($Action) {
    'open'    { $u = Web-Url $A; Start-Process $u; "Opened $u" }
    'google'  { Start-Process "https://www.google.com/search?q=$([Uri]::EscapeDataString($A))"; "Searching Google for $A." }
    'youtube' { Start-Process "https://www.youtube.com/results?search_query=$([Uri]::EscapeDataString($A))"; "Showing YouTube results for $A." }
    { $_ -in 'play', 'find' } {   # find = same lookup without opening it
        $h = Get-Page "https://www.youtube.com/results?search_query=$([Uri]::EscapeDataString($A))"
        $m = [regex]::Match($h, '(?s)"videoRenderer":\{"videoId":"([\w-]{11})".*?"title":\{"runs":\[\{"text":"((?:[^"\\]|\\.)*)"')
        if (-not $m.Success) { throw 'No video found. Use: youtube <words>.' }
        $u = "https://www.youtube.com/watch?v=$($m.Groups[1].Value)"
        if ($Action -eq 'play') { Start-Process $u }
        "$(if ($Action -eq 'play') { 'Playing on YouTube' } else { 'Top result' }): $(('"' + $m.Groups[2].Value + '"') | ConvertFrom-Json) ($u)"
    }
    'current' {   # address of the tab in the front-most browser window
        Import-Native
        Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
        $AE = [Windows.Automation.AutomationElement]
        $w = [VA.Win]::List() | Where-Object { -not $_.Minimized -and (Get-Process -Id $_.Pid -ErrorAction SilentlyContinue).ProcessName -match '^(chrome|msedge|brave|firefox|opera|vivaldi)$' } | Select-Object -First 1
        if (-not $w) { throw 'No browser window is open.' }
        $cond = New-Object Windows.Automation.PropertyCondition $AE::ControlTypeProperty, ([Windows.Automation.ControlType]::Edit)
        $e = $AE::FromHandle($w.Handle).FindFirst('Descendants', $cond)
        "Title: $($w.Title)"
        "Address: $(if ($e) { $e.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).Current.Value } else { 'not available' })"
    }
    'text' {
        $h = Get-Page (Web-Url $A)
        $h = [regex]::Replace($h, '(?is)<(script|style|noscript|svg|nav|footer|header|form|aside)\b.*?</\1>', ' ')
        $main = [regex]::Match($h, '(?is)<(article|main)\b.*?</\1>'); if ($main.Success) { $h = $main.Value }
        $h = [regex]::Replace($h, '(?i)<(/p|/h\d|br|/li|/div|/tr)[^>]*>', "`n")
        $t = [Net.WebUtility]::HtmlDecode(($h -replace '<[^>]+>')) -replace '[ \t]+', ' ' -replace '(\s*\n\s*)+', "`n"
        if ($t.Length -gt 40000) { $t = $t.Substring(0, 40000) + "`n[cut]" }
        $t.Trim()
    }
    default { 'usage: open <url> | google <words> | youtube <words> | play <words> | current | text <url>' }
}
