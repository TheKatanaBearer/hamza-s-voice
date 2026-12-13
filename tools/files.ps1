# Files on every drive. files.ps1 search|list|open|reveal|info|text|create|append|mkdir|copy|move|rename|organize|undo|convert|delete ...
param([string]$Action, [string]$A, [string]$B, [string]$C)
. "$PSScriptRoot\lib\common.ps1"
trap { Stop-Tool $_ }

$Runnable = '(?i)\.(exe|msi|msix|appx|bat|cmd|com|ps1|psm1|vbs|vbe|js|jse|wsf|hta|scr|reg|lnk|url|py|pyw|jar|cpl|msc|inf|appinstaller)$'
$Secret   = '(?i)recovery.?codes|\.credentials\.json|\\\.ssh\\|\\\.aws\\|\\\.gnupg\\|id_rsa|\.kdbx$|\.pfx$|\\(Login Data|Cookies)$'

function Full($p) {
    if (-not $p) { throw 'A path is needed.' }
    $p = [Environment]::ExpandEnvironmentVariables($p) -replace '/', '\' -replace '^(\.\\)?workspace(\\|$)', "$Workspace\"
    if ($p -match '^(?i)(desktop|documents|downloads|pictures|music|videos)(\\|$)') {
        $n = $Matches[1]
        $base = switch ($n) {
            'downloads' { "$env:USERPROFILE\Downloads" }
            'documents' { [Environment]::GetFolderPath('MyDocuments') }
            'pictures'  { [Environment]::GetFolderPath('MyPictures') }
            'music'     { [Environment]::GetFolderPath('MyMusic') }
            'videos'    { [Environment]::GetFolderPath('MyVideos') }
            default     { [Environment]::GetFolderPath('Desktop') }
        }
        $p = $base + $p.Substring($n.Length)
    }
    $x = [IO.Path]::GetFullPath($(if ([IO.Path]::IsPathRooted($p)) { $p } else { Join-Path $Workspace $p }))
    if ($x.Length -gt 3) { $x.TrimEnd('\') } else { $x }
}
function Must-Exist($p) { $x = Full $p; if (-not (Test-Path -LiteralPath $x)) { throw "Not found: $x" }; $x }
function Writable($p) {
    $x = Full $p
    foreach ($bad in $env:WINDIR, $env:ProgramFiles, ${env:ProgramFiles(x86)}, $env:ProgramData, "$env:USERPROFILE\AppData", "$env:USERPROFILE\.claude", "$env:USERPROFILE\.ssh") {
        if ($x -eq $bad -or $x -like "$bad\*") { throw "That location is protected: $x" }
    }
    if (($x -eq $Root -or $x -like "$Root\*") -and $x -notlike "$Workspace\*") { throw "The assistant may not change its own program files: $x" }
    if ($x.Length -le 3 -or $x -eq $env:USERPROFILE -or $x -eq (Split-Path $env:USERPROFILE)) { throw "That location is protected: $x" }
    $x
}
function Log-Moves($moves) { Write-Text "$State\last-moves.json" (ConvertTo-Json @($moves) -Depth 3) }

# Spreadsheet cells, one tab-separated line per row.
function Get-SheetText($p) {
    Add-Type -AssemblyName System.IO.Compression
    $fs = New-Object IO.FileStream $p, 'Open', 'Read', 'ReadWrite'
    try {
        $zip = New-Object IO.Compression.ZipArchive $fs
        $load = { param($n) $e = $zip.GetEntry($n); if ($e) { $r = New-Object IO.StreamReader $e.Open(); $x = New-Object Xml.XmlDocument; $x.LoadXml($r.ReadToEnd()); $r.Dispose(); $x } }
        $strings = @(); $ss = & $load 'xl/sharedStrings.xml'
        if ($ss) { $strings = @($ss.DocumentElement.ChildNodes | Where-Object LocalName -eq 'si' | ForEach-Object { $_.InnerText }) }
        $names = @((& $load 'xl/workbook.xml').GetElementsByTagName('sheet') | ForEach-Object { $_.GetAttribute('name') })
        $n = 0
        foreach ($e in @($zip.Entries | Where-Object { $_.FullName -match '^xl/worksheets/sheet\d+\.xml$' } | Sort-Object { [int]($_.Name -replace '\D') })) {
            "Sheet: $($names[$n])"; $n++; $rows = 0
            foreach ($row in (& $load $e.FullName).GetElementsByTagName('row')) {
                if (++$rows -gt 2000) { '[more rows not shown]'; break }
                @($row.ChildNodes | Where-Object LocalName -eq 'c' | ForEach-Object {
                    $v = $_.ChildNodes | Where-Object { $_.LocalName -in 'v', 'is' } | Select-Object -First 1
                    if ($_.GetAttribute('t') -eq 's' -and $v) { $strings[[int]$v.InnerText] } elseif ($v) { $v.InnerText } else { '' }
                }) -join "`t"
            }
        }
    } finally { $fs.Dispose() }
}

function Get-DocText($p) {
    $ext = [IO.Path]::GetExtension($p).ToLower()
    if ($ext -eq '.xlsx') { return Get-SheetText $p }
    $parts = @{ '.docx' = '^word/document\.xml$'; '.pptx' = '^ppt/slides/slide\d+\.xml$' }
    if ($parts[$ext]) {
        Add-Type -AssemblyName System.IO.Compression
        $fs = New-Object IO.FileStream $p, 'Open', 'Read', 'ReadWrite'
        try {
            $zip = New-Object IO.Compression.ZipArchive $fs
            $zip.Entries | Where-Object { $_.FullName -match $parts[$ext] } | Sort-Object { [int]('0' + ($_.Name -replace '\D')) } | ForEach-Object {
                $r = New-Object IO.StreamReader $_.Open(); $x = $r.ReadToEnd(); $r.Dispose()
                [Net.WebUtility]::HtmlDecode((($x -replace '</(w:p|a:p|si)>', "`n") -replace '<[^>]+>'))
            }
        } finally { $fs.Dispose() }
    }
    elseif ($ext -eq '.pdf') { "Use the Read tool on this PDF: $p" }
    elseif ($ext -in '.doc', '.rtf', '.odt') { 'Convert it to PDF first, then use the Read tool.' }
    else { [IO.File]::ReadAllText($p) }
}

function Convert-Doc($in, $to) {
    $from = [IO.Path]::GetExtension($in).TrimStart('.').ToLower(); $to = "$to".TrimStart('.').ToLower()
    $out = [IO.Path]::ChangeExtension($in, $to)
    if ($from -eq $to) { throw "It is already a $to file." }
    if (Test-Path -LiteralPath $out) { Confirm-Action "Overwrite $out with a new conversion." 'files.ps1' @($Action, $A, $B, $C) }
    $word = @{ pdf = 17; docx = 16; txt = 7; rtf = 6; html = 10 }
    if ($from -in 'doc', 'docx', 'rtf', 'odt', 'txt', 'html', 'htm', 'pdf' -and $word[$to]) {
        $app = New-Object -ComObject Word.Application
        try {
            $app.DisplayAlerts = 0; $app.AutomationSecurity = 3   # no prompts, macros off
            $d = $app.Documents.Open($in, $false, $true, $false); $d.SaveAs2($out, $word[$to]); $d.Close([ref]0)
        } finally { $app.Quit([ref]0) }
    } elseif ($from -in 'xls', 'xlsx', 'csv' -and $to -in 'pdf', 'csv', 'xlsx') {
        $app = New-Object -ComObject Excel.Application
        try {
            $app.DisplayAlerts = $false; $app.AutomationSecurity = 3
            $d = $app.Workbooks.Open($in, 0, $true)
            if ($to -eq 'pdf') { $d.ExportAsFixedFormat(0, $out) } else { $d.SaveAs($out, $(if ($to -eq 'csv') { 6 } else { 51 })) }
            $d.Close($false)
        } finally { $app.Quit() }
    } elseif ($from -in 'ppt', 'pptx' -and $to -eq 'pdf') {
        $app = New-Object -ComObject PowerPoint.Application
        $had = $app.Presentations.Count
        try { $d = $app.Presentations.Open($in, -1, 0, 0); $d.SaveAs($out, 32); $d.Close() } finally { if (-not $had) { $app.Quit() } }
    } elseif ($from -in 'png', 'jpg', 'jpeg', 'bmp', 'gif', 'tif', 'tiff' -and $to -in 'png', 'jpg', 'jpeg', 'bmp', 'gif') {
        Add-Type -AssemblyName System.Drawing
        $f = if ($to -in 'jpg', 'jpeg') { 'Jpeg' } else { (Get-Culture).TextInfo.ToTitleCase($to) }
        $i = [Drawing.Image]::FromFile($in)
        try { $i.Save($out, [Drawing.Imaging.ImageFormat]::$f) } finally { $i.Dispose() }
    } else { throw "Cannot convert $from to $to. Supported: Word/PDF/text, Excel to PDF/CSV, PowerPoint to PDF, and images." }
    "Converted to $out"
}

switch ($Action) {
    'search' {   # A = words, B = optional folder
        $words = @($A -split '\s+' | Where-Object { $_ })
        if (-not $words) { throw 'Give at least one word from the file name.' }
        $roots = if ($B) { Must-Exist $B } else { (([IO.DriveInfo]::GetDrives() | Where-Object { $_.IsReady -and $_.DriveType -eq 'Fixed' }).Name) -join ';' }
        & "$Root\bin\findfile.exe" 30 $roots.TrimEnd('\') @words
    }
    'list' {
        $p = Must-Exist $A
        $i = @(Get-ChildItem -LiteralPath $p | Sort-Object LastWriteTime -Descending)
        "$($i.Count) items in $p, newest first:"
        $i | Select-Object -First 60 | ForEach-Object { '{0:yyyy-MM-dd}  {1,12}  {2}' -f $_.LastWriteTime, $(if ($_.PSIsContainer) { '<DIR>' } else { $_.Length }), $_.Name }
    }
    'open' {
        $p = Must-Exist $A
        if ($p -match $Runnable) { Confirm-Action "Run the program or script $p." 'files.ps1' @($Action, $A, $B, $C) }
        Invoke-Item -LiteralPath $p; "Opened $p"
    }
    'reveal' { $p = Must-Exist $A; Start-Process explorer.exe "/select,`"$p`""; "Showing $p in File Explorer." }
    'info' {
        $i = Get-Item -LiteralPath (Must-Exist $A) -Force
        if ($i.PSIsContainer) {
            $m = Get-ChildItem -LiteralPath $i.FullName -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum
            "$($i.FullName): folder, $($m.Count) files, $([math]::Round($m.Sum / 1MB, 1)) MB, modified $($i.LastWriteTime)"
        } else { "$($i.FullName): $([math]::Round($i.Length / 1KB, 1)) KB, modified $($i.LastWriteTime)" }
    }
    'text' {
        $p = Must-Exist $A
        if ($p -match $Secret) { throw 'That file looks like passwords or keys, so it stays private.' }
        $s = (Get-DocText $p) -join "`n"
        if ($s.Length -gt 60000) { $s.Substring(0, 60000) + "`n[cut: $($s.Length) characters in total]" } else { $s }
    }
    'append' { $p = Writable $A; [IO.File]::AppendAllText($p, ($B -replace '\\n', "`r`n") + "`r`n", $Utf8); "Added to $p" }
    'create' {
        $p = Writable $A
        if (Test-Path -LiteralPath $p) { Confirm-Action "Overwrite $p, replacing everything in it." 'files.ps1' @($Action, $A, $B, $C) }
        [void][IO.Directory]::CreateDirectory((Split-Path $p)); Write-Text $p ($B -replace '\\n', "`r`n"); "Created $p"
    }
    'mkdir' { $p = Writable $A; [void][IO.Directory]::CreateDirectory($p); "Folder ready: $p" }
    { $_ -in 'copy', 'move', 'rename' } {
        $src = Must-Exist $A
        if ($src -match $Secret) { throw 'That file looks like passwords or keys, so it is left alone.' }
        if ($Action -ne 'copy') { [void](Writable $src) }
        if ($Action -eq 'rename') {
            if (-not $B -or $B -match '[\\/:]') { throw 'Give only the new name.' }
            $dst = Join-Path (Split-Path $src) $B
        } else {
            $dst = Full $B
            if (Test-Path -LiteralPath $dst -PathType Container) { $dst = Join-Path $dst (Split-Path $src -Leaf) }
        }
        $dst = Writable $dst
        if ($dst -eq $src -and $dst -ceq $src) { throw 'The source and destination are the same.' }
        if ((Test-Path -LiteralPath $dst) -and $dst -ne $src) {
            if (Test-Path -LiteralPath $dst -PathType Container) { throw "A folder already exists at $dst." }
            Confirm-Action "$Action $src over the existing file $dst, replacing it." 'files.ps1' @($Action, $A, $B, $C)
            Remove-Item -LiteralPath $dst -Force
        }
        [void][IO.Directory]::CreateDirectory((Split-Path $dst))
        if ($Action -eq 'copy') { Copy-Item -LiteralPath $src -Destination $dst -Recurse; "Copied to $dst" }
        else { Move-Item -LiteralPath $src -Destination $dst; Log-Moves @(@{ from = $src; to = $dst }); "Now at $dst" }
    }
    'organize' {   # sorts loose files into folders by type; can be undone
        $p = Writable (Must-Exist $A)
        $kinds = [ordered]@{
            Images = 'jpg jpeg png gif bmp webp svg heic tif tiff ico'; Documents = 'pdf doc docx txt rtf odt md epub'
            Spreadsheets = 'xls xlsx csv ods'; Presentations = 'ppt pptx odp'; Videos = 'mp4 mkv avi mov wmv webm'
            Music = 'mp3 wav flac m4a aac ogg wma'; Archives = 'zip rar 7z tar gz iso'; Installers = 'exe msi msix'
            Code = 'c cpp h hpp py js ts java cs html css json xml sql asm ipynb'
        }
        $moves = @()
        foreach ($f in Get-ChildItem -LiteralPath $p -File) {
            $ext = $f.Extension.TrimStart('.').ToLower()
            $k = $kinds.Keys | Where-Object { $ext -and ($kinds[$_] -split ' ') -contains $ext } | Select-Object -First 1
            if (-not $k) { continue }
            $to = Join-Path (Join-Path $p $k) $f.Name
            if (Test-Path -LiteralPath $to) { "Skipped $($f.Name): already in $k"; continue }
            [void][IO.Directory]::CreateDirectory((Split-Path $to))
            Move-Item -LiteralPath $f.FullName -Destination $to
            $moves += @{ from = $f.FullName; to = $to; kind = $k }
            Log-Moves $moves
        }
        $sum = ($moves | ForEach-Object { $_.kind } | Group-Object | ForEach-Object { "$($_.Count) to $($_.Name)" }) -join ', '
        "Moved $($moves.Count) files. $sum. Say undo to put them back."
    }
    'undo' {
        $log = "$State\last-moves.json"
        if (-not (Test-Path $log)) { throw 'There is no move to undo.' }
        $n = 0
        foreach ($m in @(Read-Json $log | ForEach-Object { $_ })) {
            if ((Test-Path -LiteralPath $m.to) -and -not (Test-Path -LiteralPath $m.from)) { Move-Item -LiteralPath $m.to -Destination $m.from; $n++ }
        }
        Remove-Item $log; "Put $n item(s) back."
    }
    'convert' { $p = Must-Exist $A; [void](Writable $p); Convert-Doc $p $B }
    'delete' {
        $p = Writable (Must-Exist $A)
        $dir = (Get-Item -LiteralPath $p -Force).PSIsContainer
        $what = if ($dir) { "the folder $p and the $(@(Get-ChildItem -LiteralPath $p -Recurse -File -Force -ErrorAction SilentlyContinue).Count) files in it" } else { "the file $p" }
        Confirm-Action "Move $what to the Recycle Bin." 'files.ps1' @($Action, $A, $B, $C)
        Add-Type -AssemblyName Microsoft.VisualBasic
        if ($dir) { [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory($p, 'OnlyErrorDialogs', 'SendToRecycleBin') }
        else { [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($p, 'OnlyErrorDialogs', 'SendToRecycleBin') }
        "Moved to the Recycle Bin: $p"
    }
    default { 'usage: search <words> [folder] | list|open|reveal|info|text|mkdir|organize|delete <path> | create|append <path> <text> | copy|move <path> <to> | rename <path> <new name> | convert <path> <pdf|docx|...> | undo' }
}
