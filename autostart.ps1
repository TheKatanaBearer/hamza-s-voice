# autostart.ps1 on|off   start Hamza when you sign in to Windows
param([string]$Mode = 'on')
$link = Join-Path ([Environment]::GetFolderPath('Startup')) 'Hamza.lnk'
foreach ($name in 'Claude Voice', 'Rafiq') {  # its earlier names
    $old = Join-Path (Split-Path $link) "$name.lnk"
    if (Test-Path $old) { Remove-Item $old }
}
if ($Mode -eq 'off') { if (Test-Path $link) { Remove-Item $link }; 'Hamza will no longer start with Windows.'; exit }
$s = (New-Object -ComObject WScript.Shell).CreateShortcut($link)
$s.TargetPath = "$PSScriptRoot\.venv\Scripts\pythonw.exe"; $s.Arguments = "`"$PSScriptRoot\assistant.py`" --background"
$s.WorkingDirectory = $PSScriptRoot; $s.Description = 'Hamza'; $s.Save()
'Hamza will start when you sign in.'
