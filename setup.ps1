# Builds the native helpers and installs the Python packages. Safe to run again.
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
New-Item -ItemType Directory -Force "$root\bin", "$root\state", "$root\workspace", "$root\models" | Out-Null

Remove-Item "$root\bin\VoiceNative.dll" -ErrorAction SilentlyContinue
Add-Type -Path "$root\src\native.cs" -OutputAssembly "$root\bin\VoiceNative.dll" -OutputType Library
"built VoiceNative.dll"

$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw 'Visual Studio C++ tools were not found.' }
$bat = "$root\bin\build.cmd"
@"
@call "$vs\VC\Auxiliary\Build\vcvars64.bat" >nul
@cl /nologo /std:c++17 /O2 /EHsc /W3 /utf-8 /Fe"$root\bin\findfile.exe" /Fo"$root\bin\\" "$root\src\findfile.cpp"
"@ | Set-Content $bat -Encoding ascii
& cmd.exe /c $bat
if ($LASTEXITCODE) { throw 'findfile.exe failed to build.' }
Remove-Item $bat, "$root\bin\findfile.obj"
"built findfile.exe"

if (-not (Test-Path "$root\.venv")) { python -m venv "$root\.venv" }
& "$root\.venv\Scripts\python.exe" -m pip install -q --disable-pip-version-check sounddevice numpy soxr sherpa-onnx livekit supertonic pystray pillow psutil
$asr = 'sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8'; $from = 'https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models'
if (-not (Test-Path "$root\models\silero_vad.onnx")) { curl.exe -sSfL -o "$root\models\silero_vad.onnx" "$from/silero_vad.onnx" }
if (-not (Test-Path "$root\models\$asr\tokens.txt")) {
    "downloading speech recognition (460 MB)..."
    curl.exe -sSfL -o "$root\models\asr.tar.bz2" "$from/$asr.tar.bz2"
    tar.exe -xjf "$root\models\asr.tar.bz2" -C "$root\models"
    Remove-Item "$root\models\asr.tar.bz2"
}
"python packages ready"
