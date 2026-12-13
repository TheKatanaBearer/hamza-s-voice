# C++ with MSVC. code.ps1 check|run|debug|window <file.cpp> [input]
#   check = compile with warnings; run = optimised, output captured; debug = AddressSanitizer; window = run in its own console
param([string]$Action, [string]$File, [string]$InputText, [string]$Version)
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }
if ($Action -notin 'check', 'run', 'debug', 'window') { 'usage: check|run|debug|window <file.cpp> [input text, \n for new lines]'; exit }
$src = [IO.Path]::GetFullPath($(if ([IO.Path]::IsPathRooted($File)) { $File } else { Join-Path $Workspace ($File -replace '^workspace[\\/]') }))
if ($src -notmatch '\.(cpp|cc|cxx|c)$' -or -not (Test-Path -LiteralPath $src)) { throw "Not a C++ source file: $src" }

# Programs that can touch files, processes, the registry or the network need a yes before they run.
$risky = '(?i)\b(system|_popen|popen|_?w?exec[lv]p?e?|_?w?spawn[lv]p?e?|CreateProcess\w*|ShellExecute\w*|WinExec|remove_all|_?w?remove(?=\s*\(\s*["\w])|_?w?unlink|_?w?rmdir|rename|DeleteFile\w*|RemoveDirectory\w*|MoveFile\w*|SHFileOperation\w*|IFileOperation|Reg(Set|Delete|Create)\w*|ExitWindows\w*|InitiateSystemShutdown\w*|TerminateProcess|LoadLibrary\w*|GetProcAddress|SendInput|keybd_event|URLDownload\w*|WinHttp\w*|Internet(Open|Connect)\w*|socket|ofstream|fstream|_?w?fopen(_s)?|freopen(_s)?|CreateFile\w*|__asm|filesystem)\b'
if ($Action -ne 'check') {
    $files = @(Get-ChildItem -LiteralPath (Split-Path $src) -File | Where-Object { $_.FullName -eq $src -or $_.Extension -match '^\.(h|hpp|hxx|inl|ipp)$' })
    $hits = $files | ForEach-Object { [regex]::Matches([IO.File]::ReadAllText($_.FullName), $risky) } | ForEach-Object { $_.Value } | Sort-Object -Unique
    if ($hits) {
        # The source hash is part of the request, so a yes covers only this version of the code.
        $h = Get-ActionHash 'src' @($files | ForEach-Object { (Get-FileHash -LiteralPath $_.FullName).Hash })
        Confirm-Action "Run $(Split-Path $src -Leaf), a program that may change files, start programs or use the network. It uses $($hits -join ', ')." 'code.ps1' @($Action, $File, $InputText, $h)
    }
}
$inst = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer"
$vs = & "$inst\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
$out = "$Workspace\build"; New-Item -ItemType Directory -Force $out | Out-Null
$name = [IO.Path]::GetFileNameWithoutExtension($src); $exe = "$out\$name.exe"
$opt = if ($Action -eq 'debug') { '/Od /Zi /MD /fsanitize=address' } else { '/O2' }
$std = if ($src -match '\.c$') { '/std:c17' } else { '/std:c++20 /EHsc' }
$cmd = "$out\$name.build.cmd"
Write-Text $cmd (@(
    '@chcp 65001 >nul'
    "@set `"PATH=%PATH%;$inst`""
    "@call `"$vs\VC\Auxiliary\Build\vcvars64.bat`" >nul"
    "@cl /nologo /W4 /utf-8 $std $opt /Fe`"$exe`" /Fo`"$out\\`" /Fd`"$out\\`" `"$src`" /link /INCREMENTAL:NO"
    '@if errorlevel 1 exit /b 1'
    "@set PATH>`"$out\$name.env`""
) -join "`r`n")
$log = (& cmd.exe /c $cmd | Out-String).Trim()
if ($LASTEXITCODE) { "COMPILE FAILED`n$log"; exit 1 }
"Compiled$(if ($log -match 'warning') { " with warnings:`n$log" } else { '.' })"
if ($Action -eq 'check') { exit }
if ($Action -eq 'window') { Start-Process cmd.exe "/k `"`"$exe`"`"" -WorkingDirectory (Split-Path $src); 'Running in its own window.'; exit }

$si = New-Object Diagnostics.ProcessStartInfo $exe
$si.UseShellExecute = $false; $si.CreateNoWindow = $true
$si.RedirectStandardInput = $true; $si.RedirectStandardOutput = $true; $si.RedirectStandardError = $true
$si.StandardOutputEncoding = $Utf8; $si.StandardErrorEncoding = $Utf8
$si.WorkingDirectory = Split-Path $src
$si.EnvironmentVariables['PATH'] = ([IO.File]::ReadAllLines("$out\$name.env") | Where-Object { $_ -match '^PATH=' } | Select-Object -First 1) -replace '^PATH='
try { [Console]::InputEncoding = $Utf8 } catch {}   # otherwise .NET sends a byte-order mark first
$p = [Diagnostics.Process]::Start($si)
$o = $p.StandardOutput.ReadToEndAsync(); $e = $p.StandardError.ReadToEndAsync()
try { if ($InputText) { $b = $Utf8.GetBytes(($InputText -replace '\\n', "`n") + "`n"); $p.StandardInput.BaseStream.Write($b, 0, $b.Length); $p.StandardInput.BaseStream.Flush() }; $p.StandardInput.BaseStream.Close() } catch {}
$done = $p.WaitForExit(20000)
if (-not $done) { $p.Kill(); $p.WaitForExit() }
$t = $o.Result; if ($t.Length -gt 8000) { $t = $t.Substring(0, 8000) + "`n[cut]" }
"OUTPUT:`n$t"
if ($e.Result) { "ERRORS:`n" + $e.Result.Substring(0, [Math]::Min(5000, $e.Result.Length)) }
if ($done) { "Exit code $($p.ExitCode)." } else { 'Stopped after 20 seconds (endless loop, or waiting for input?).' }
