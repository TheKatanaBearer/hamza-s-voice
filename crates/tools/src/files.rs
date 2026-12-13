//! Files on every drive.
use crate::{Args, breaks, gate::confirm, search};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local};
use common::disp::{Disp, b, i, s};
use common::{cut, root, state, workspace};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf, absolute};
use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, MOVEFILE_COPY_ALLOWED, MoveFileExW};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, PCWSTR};

const RUNNABLE: &str = r"(?i)\.(exe|msi|msix|appx|bat|cmd|com|ps1|psm1|vbs|vbe|js|jse|wsf|hta|scr|reg|lnk|url|py|pyw|jar|cpl|msc|inf|appinstaller)$";
const SECRET: &str = r"(?i)recovery.?codes|\.credentials\.json|\\\.ssh\\|\\\.aws\\|\\\.gnupg\\|id_rsa|\.kdbx$|\.pfx$|\\(Login Data|Cookies)$";
const USAGE: &str = "usage: search <words> [folder] | list|open|reveal|info|text|mkdir|organize|delete <path> | create|append <path> <text> | copy|move <path> <to> | rename <path> <new name> | convert <path> <pdf|docx|...> | undo";

fn fits(pattern: &str, p: &Path) -> bool {
    Regex::new(pattern).expect("a valid pattern").is_match(&p.to_string_lossy())
}
fn low(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}
/// Is `p` this folder, or somewhere in it?
fn within(p: &Path, folder: &Path) -> bool {
    let (p, folder) = (low(p), low(folder));
    p == folder || p.starts_with(&format!(r"{}\", folder.trim_end_matches('\\')))
}
fn extension(p: &Path) -> String {
    p.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}
fn folder_of(p: &Path) -> &Path {
    p.parent().unwrap_or(p)
}

pub fn shell_open(what: &str, arguments: &str) -> Result<()> {
    let (file, args) = (HSTRING::from(what), HSTRING::from(arguments));
    let args = if arguments.is_empty() { PCWSTR::null() } else { PCWSTR(args.as_ptr()) };
    let code = unsafe { ShellExecuteW(None, PCWSTR::null(), &file, args, PCWSTR::null(), SW_SHOWNORMAL) };
    if code.0 as usize <= 32 {
        bail!("Windows could not open {what}.");
    }
    Ok(())
}

pub fn known_folder(id: &GUID) -> Result<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = p.to_string();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        Ok(path?.into())
    }
}

/// The complete path for what the user or Claude called it: "Desktop/notes.txt", "workspace/a.cpp", "%TEMP%", "D:\x".
fn full(given: &str) -> Result<PathBuf> {
    if given.trim().is_empty() {
        bail!("A path is needed.");
    }
    let variable = Regex::new(r"%([^%]+)%")?;
    let expanded = variable.replace_all(given, |m: &regex::Captures| std::env::var(&m[1]).unwrap_or_else(|_| m[0].into()));
    let p = expanded.replace('/', r"\");
    if p.starts_with(r"\\?\") || p.starts_with(r"\\.\") {
        bail!("Give an ordinary path.");
    }
    let p = p.strip_prefix(r".\").unwrap_or(&p);
    let (first, rest) = p.split_once('\\').unwrap_or((p, ""));
    let base = match first.to_lowercase().as_str() {
        "workspace" => Some(workspace()),
        "desktop" => Some(known_folder(&FOLDERID_Desktop)?),
        "documents" => Some(known_folder(&FOLDERID_Documents)?),
        "downloads" => Some(known_folder(&FOLDERID_Downloads)?),
        "pictures" => Some(known_folder(&FOLDERID_Pictures)?),
        "music" => Some(known_folder(&FOLDERID_Music)?),
        "videos" => Some(known_folder(&FOLDERID_Videos)?),
        _ => None,
    };
    let x = match base {
        Some(b) if rest.is_empty() => b,
        Some(b) => b.join(rest),
        None => workspace().join(p), // an absolute path stays as it is
    };
    let x = absolute(x)?.to_string_lossy().into_owned();
    Ok(if x.len() > 3 { x.trim_end_matches('\\').into() } else { x.into() })
}
fn must_exist(given: &str) -> Result<PathBuf> {
    let x = full(given)?;
    if !x.exists() {
        bail!("Not found: {}", x.display());
    }
    Ok(x)
}
/// Refuses Windows' own folders, programs, settings, keys and the assistant itself.
fn writable(x: PathBuf) -> Result<PathBuf> {
    let home = PathBuf::from(std::env::var("USERPROFILE")?);
    let system = ["WINDIR", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData"];
    let mut closed: Vec<PathBuf> = system.iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
    closed.extend(["AppData", ".claude", ".ssh"].map(|d| home.join(d)));
    if closed.iter().any(|c| within(&x, c)) {
        bail!("That location is protected: {}", x.display());
    }
    if within(&x, root()) && (!within(&x, &workspace()) || low(&x) == low(&workspace())) {
        bail!("The assistant may not change its own program files: {}", x.display());
    }
    if x.as_os_str().len() <= 3 || low(&x) == low(&home) || low(&x) == low(folder_of(&home)) {
        bail!("That location is protected: {}", x.display());
    }
    Ok(x)
}

#[derive(Serialize, Deserialize)]
struct Move {
    from: PathBuf,
    to: PathBuf,
}
fn log_moves(moves: &[Move]) -> Result<()> {
    Ok(std::fs::write(state().join("last-moves.json"), serde_json::to_string_pretty(moves)?)?)
}
/// Never replaces anything: Windows refuses if the destination exists.
fn move_to(from: &Path, to: &Path) -> Result<()> {
    unsafe { MoveFileExW(&HSTRING::from(from), &HSTRING::from(to), MOVEFILE_COPY_ALLOWED) }
        .with_context(|| format!("Could not move {}", from.display()))
}
fn copy_to(from: &Path, to: &Path) -> Result<()> {
    if !from.is_dir() {
        std::fs::copy(from, to).with_context(|| format!("Could not copy {}", from.display()))?;
        return Ok(());
    }
    if within(to, from) {
        bail!("A folder cannot be copied into itself.");
    }
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        copy_to(&e.path(), &to.join(e.file_name()))?;
    }
    Ok(())
}
/// The number of files in a folder, and their size together.
fn measure(dir: &Path) -> (u64, u64) {
    let mut sum = (0, 0);
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(m) = e.metadata() else { continue };
        if m.is_dir() {
            let (n, size) = measure(&e.path());
            sum = (sum.0 + n, sum.1 + size);
        } else if m.is_file() {
            sum = (sum.0 + 1, sum.1 + m.len());
        }
    }
    sum
}
fn when(m: &std::fs::Metadata) -> DateTime<Local> {
    m.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH).into()
}
fn recycle(p: &Path) -> Result<()> {
    let mut from: Vec<u16> = p.to_string_lossy().encode_utf16().collect();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        // asks on screen if something is too big for the Recycle Bin and would really be deleted
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING).0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 || op.fAnyOperationsAborted.as_bool() || p.exists() {
        bail!("Windows could not delete {} (it may be open in a program).", p.display());
    }
    Ok(())
}

// ---- reading documents ----
/// Text in whatever encoding the file announces, otherwise UTF-8.
fn decode(bytes: &[u8]) -> String {
    let wide = |b: &[u8], join: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&b.chunks_exact(2).map(|c| join([c[0], c[1]])).collect::<Vec<_>>())
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into(),
        [0xFF, 0xFE, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => wide(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into(),
    }
}
/// The parts of an Office file that match, in the order of their numbers.
fn parts(p: &Path, pattern: &str) -> Result<Vec<String>> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(p)?).context("This file is damaged or has a password.")?;
    let wanted = Regex::new(pattern)?;
    let number = |n: &str| n.rsplit('/').next().unwrap_or("").chars().filter(char::is_ascii_digit).collect::<String>();
    let mut names: Vec<String> = zip.file_names().filter(|n| wanted.is_match(n)).map(String::from).collect();
    names.sort_by_key(|n| number(n).parse::<u32>().unwrap_or(0));
    names
        .iter()
        .map(|n| {
            let mut text = String::new();
            zip.by_name(n)?.read_to_string(&mut text)?;
            Ok(text)
        })
        .collect()
}
/// Spreadsheet cells, one tab-separated line per row.
fn sheet_text(p: &Path) -> Result<String> {
    fn all_text(n: roxmltree::Node) -> String {
        n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect()
    }
    let named = |n: &roxmltree::Node, name: &str| n.tag_name().name() == name;
    let mut strings = vec![];
    for x in parts(p, r"^xl/sharedStrings\.xml$")? {
        let doc = roxmltree::Document::parse(&x)?;
        strings = doc.root_element().children().filter(|n| named(n, "si")).map(all_text).collect();
    }
    let mut names = vec![];
    for x in parts(p, r"^xl/workbook\.xml$")? {
        let doc = roxmltree::Document::parse(&x)?;
        names = doc.descendants().filter(|n| named(n, "sheet")).filter_map(|n| n.attribute("name").map(String::from)).collect();
    }
    let mut out = vec![];
    for (k, x) in parts(p, r"^xl/worksheets/sheet\d+\.xml$")?.iter().enumerate() {
        out.push(format!("Sheet: {}", names.get(k).map_or("", |s| s)));
        let doc = roxmltree::Document::parse(x)?;
        for (r, row) in doc.descendants().filter(|n| named(n, "row")).enumerate() {
            if r >= 2000 {
                out.push("[more rows not shown]".into());
                break;
            }
            let cells = row.children().filter(|n| named(n, "c")).map(|c| {
                let Some(v) = c.children().find(|n| named(n, "v") || named(n, "is")) else { return String::new() };
                let v = all_text(v);
                if c.attribute("t") == Some("s") {
                    v.parse::<usize>().ok().and_then(|n| strings.get(n).cloned()).unwrap_or_default()
                } else {
                    v
                }
            });
            out.push(cells.collect::<Vec<_>>().join("\t"));
        }
    }
    Ok(out.join("\n"))
}
fn doc_text(p: &Path) -> Result<String> {
    let pattern = match extension(p).as_str() {
        "xlsx" => return sheet_text(p),
        "docx" => r"^word/document\.xml$",
        "pptx" => r"^ppt/slides/slide\d+\.xml$",
        "pdf" => return Ok(format!("Use the Read tool on this PDF: {}", p.display())),
        "doc" | "rtf" | "odt" => return Ok("Convert it to PDF first, then use the Read tool.".into()),
        _ => return Ok(decode(&std::fs::read(p)?)),
    };
    let (paragraph, tag) = (Regex::new("</(w:p|a:p|si)>")?, Regex::new("<[^>]+>")?);
    let texts = parts(p, pattern)?.into_iter().map(|x| {
        let x = paragraph.replace_all(&x, "\n").into_owned();
        html_escape::decode_html_entities(&tag.replace_all(&x, "")).into_owned()
    });
    Ok(texts.collect::<Vec<_>>().join("\n"))
}

// ---- converting ----
/// Let an Office program do it, with no prompts and macros off. It is closed again whatever happens.
fn office(program: &str, work: impl FnOnce(&Disp) -> Result<()>) -> Result<()> {
    let app = Disp::create(program)?;
    let others = if program.starts_with("Power") { app.obj("Presentations", &[])?.num("Count").unwrap_or(0.0) } else { 0.0 };
    let done = work(&app);
    if others == 0.0 {
        let _ = if program.starts_with("Word") { app.call("Quit", &[i(0)]) } else { app.call("Quit", &[]) };
    }
    done
}
fn convert(input: &Path, to: &str, a: &Args) -> Result<()> {
    let (from, to) = (extension(input), to.trim_start_matches('.').to_lowercase());
    if from == to {
        bail!("It is already a {to} file.");
    }
    let known = ["pdf", "docx", "txt", "rtf", "html", "csv", "xlsx", "png", "jpg", "jpeg", "bmp", "gif"];
    let unsupported = || {
        format!("Cannot convert {from} to {to}. Supported: Word/PDF/text, Excel to PDF/CSV, PowerPoint to PDF, and images.")
    };
    if !known.contains(&to.as_str()) {
        bail!(unsupported());
    }
    let out = input.with_extension(&to);
    if out.exists() {
        confirm(&format!("Overwrite {} with a new conversion.", out.display()), "files", a.exact(4))?;
    }
    let (source, target) = (s(&input.to_string_lossy()), s(&out.to_string_lossy()));
    let word = [("pdf", 17), ("docx", 16), ("txt", 7), ("rtf", 6), ("html", 10)].iter().find(|(e, _)| *e == to);
    match (from.as_str(), to.as_str()) {
        ("doc" | "docx" | "rtf" | "odt" | "txt" | "html" | "htm" | "pdf", _) if word.is_some() => {
            office("Word.Application", |app| {
                app.put("DisplayAlerts", i(0))?;
                app.put("AutomationSecurity", i(3))?;
                let d = app.obj("Documents", &[])?.obj("Open", &[source, b(false), b(true), b(false)])?;
                let saved = d.call("SaveAs2", &[target, i(word.unwrap().1)]);
                d.call("Close", &[i(0)])?;
                saved.map(drop)
            })?
        }
        ("xls" | "xlsx" | "csv", "pdf" | "csv" | "xlsx") => office("Excel.Application", |app| {
            app.put("DisplayAlerts", b(false))?;
            app.put("AutomationSecurity", i(3))?;
            let d = app.obj("Workbooks", &[])?.obj("Open", &[source, i(0), b(true)])?;
            let saved = if to == "pdf" {
                d.call("ExportAsFixedFormat", &[i(0), target])
            } else {
                d.call("SaveAs", &[target, i(if to == "csv" { 6 } else { 51 })])
            };
            d.call("Close", &[b(false)])?;
            saved.map(drop)
        })?,
        ("ppt" | "pptx", "pdf") => office("PowerPoint.Application", |app| {
            let d = app.obj("Presentations", &[])?.obj("Open", &[source, i(-1), i(0), i(0)])?;
            let saved = d.call("SaveAs", &[target, i(32)]);
            d.call("Close", &[])?;
            saved.map(drop)
        })?,
        ("png" | "jpg" | "jpeg" | "bmp" | "gif" | "tif" | "tiff", "png" | "jpg" | "jpeg" | "bmp" | "gif") => {
            let picture = image::open(input)?;
            // JPEG has no transparency
            if to.starts_with('j') { picture.to_rgb8().save(&out)? } else { picture.save(&out)? }
        }
        _ => bail!(unsupported()),
    }
    println!("Converted to {}", out.display());
    Ok(())
}

const KINDS: [(&str, &str); 9] = [
    ("Images", "jpg jpeg png gif bmp webp svg heic tif tiff ico"),
    ("Documents", "pdf doc docx txt rtf odt md epub"),
    ("Spreadsheets", "xls xlsx csv ods"),
    ("Presentations", "ppt pptx odp"),
    ("Videos", "mp4 mkv avi mov wmv webm"),
    ("Music", "mp3 wav flac m4a aac ogg wma"),
    ("Archives", "zip rar 7z tar gz iso"),
    ("Installers", "exe msi msix"),
    ("Code", "c cpp h hpp py js ts java cs html css json xml sql asm ipynb"),
];

fn fixed_drives() -> Vec<PathBuf> {
    const FIXED: u32 = 3;
    let bits = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|n| bits & (1 << n) != 0)
        .map(|n| format!(r"{}:\", (b'A' + n) as char))
        .filter(|d| unsafe { GetDriveTypeW(&HSTRING::from(d.as_str())) } == FIXED)
        .map(PathBuf::from)
        .collect()
}

pub fn run(a: &Args) -> Result<()> {
    let action = a.action();
    let existing = || must_exist(a.at(1));
    match action {
        "search" => {
            let words: Vec<String> = a.at(1).split_whitespace().map(String::from).collect();
            if words.is_empty() {
                bail!("Give at least one word from the file name.");
            }
            let roots = if a.at(2).is_empty() { fixed_drives() } else { vec![must_exist(a.at(2))?] };
            println!("{}", search::run(30, roots, &words).join("\n"));
        }
        "list" => {
            let p = existing()?;
            let mut all: Vec<_> = std::fs::read_dir(&p)?.flatten().filter_map(|e| Some((e.metadata().ok()?, e))).collect();
            all.retain(|(m, _)| std::os::windows::fs::MetadataExt::file_attributes(m) & 0x2 == 0); // not the hidden ones
            all.sort_by_key(|(m, _)| std::cmp::Reverse(when(m)));
            println!("{} items in {}, newest first:", all.len(), p.display());
            for (m, e) in all.iter().take(60) {
                let size = if m.is_dir() { "<DIR>".into() } else { m.len().to_string() };
                println!("{}  {size:>12}  {}", when(m).format("%Y-%m-%d"), e.file_name().to_string_lossy());
            }
        }
        "open" => {
            let p = existing()?;
            if fits(RUNNABLE, &p) {
                confirm(&format!("Run the program or script {}.", p.display()), "files", a.exact(4))?;
            }
            shell_open(&p.to_string_lossy(), "")?;
            println!("Opened {}", p.display());
        }
        "reveal" => {
            let p = existing()?;
            shell_open("explorer.exe", &format!("/select,\"{}\"", p.display()))?;
            println!("Showing {} in File Explorer.", p.display());
        }
        "info" => {
            let p = existing()?;
            let m = p.metadata()?;
            let date = when(&m).format("%Y-%m-%d %H:%M");
            if m.is_dir() {
                let (n, size) = measure(&p);
                println!("{}: folder, {n} files, {:.1} MB, modified {date}", p.display(), size as f64 / 1048576.0);
            } else {
                println!("{}: {:.1} KB, modified {date}", p.display(), m.len() as f64 / 1024.0);
            }
        }
        "text" => {
            let p = existing()?;
            if fits(SECRET, &p) {
                bail!("That file looks like passwords or keys, so it stays private.");
            }
            let t = doc_text(&p)?;
            let n = t.chars().count();
            if n > 60000 {
                println!("{}\n[cut: {n} characters in total]", cut(&t, 60000));
            } else {
                println!("{t}");
            }
        }
        "append" => {
            let p = writable(full(a.at(1))?)?;
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&p)?;
            write!(f, "{}\r\n", breaks(a.at(2), "\r\n"))?;
            println!("Added to {}", p.display());
        }
        "create" => {
            let p = writable(full(a.at(1))?)?;
            if p.exists() {
                confirm(&format!("Overwrite {}, replacing everything in it.", p.display()), "files", a.exact(4))?;
            }
            std::fs::create_dir_all(folder_of(&p))?;
            std::fs::write(&p, breaks(a.at(2), "\r\n"))?;
            println!("Created {}", p.display());
        }
        "mkdir" => {
            let p = writable(full(a.at(1))?)?;
            std::fs::create_dir_all(&p)?;
            println!("Folder ready: {}", p.display());
        }
        "copy" | "move" | "rename" => {
            let src = existing()?;
            if fits(SECRET, &src) {
                bail!("That file looks like passwords or keys, so it is left alone.");
            }
            let src = if action == "copy" { src } else { writable(src)? };
            let to = a.at(2);
            let dst = if action == "rename" {
                if to.is_empty() || to.contains(['\\', '/', ':']) {
                    bail!("Give only the new name.");
                }
                folder_of(&src).join(to)
            } else {
                let dst = full(to)?;
                if dst.is_dir() { dst.join(src.file_name().unwrap_or_default()) } else { dst }
            };
            let dst = writable(dst)?;
            if dst == src {
                bail!("The source and destination are the same.");
            }
            if dst.exists() && low(&dst) != low(&src) {
                if dst.is_dir() {
                    bail!("A folder already exists at {}.", dst.display());
                }
                let what = format!("{action} {} over the existing file {}, replacing it.", src.display(), dst.display());
                confirm(&what, "files", a.exact(4))?;
                std::fs::remove_file(&dst)?;
            }
            std::fs::create_dir_all(folder_of(&dst))?;
            if action == "copy" {
                copy_to(&src, &dst)?;
                println!("Copied to {}", dst.display());
            } else {
                move_to(&src, &dst)?;
                println!("Now at {}", dst.display());
                log_moves(&[Move { from: src, to: dst }])?;
            }
        }
        "organize" => {
            // sorts loose files into folders by type; can be undone
            let p = writable(existing()?)?;
            let (mut moves, mut counts) = (vec![], [0; KINDS.len()]);
            for e in std::fs::read_dir(&p)?.flatten().filter(|e| e.path().is_file()) {
                let (from, ext) = (e.path(), extension(&e.path()));
                let Some(k) = KINDS.iter().position(|(_, all)| all.split(' ').any(|x| x == ext)) else { continue };
                let to = p.join(KINDS[k].0).join(e.file_name());
                if to.exists() {
                    println!("Skipped {}: already in {}", e.file_name().to_string_lossy(), KINDS[k].0);
                    continue;
                }
                std::fs::create_dir_all(folder_of(&to))?;
                move_to(&from, &to)?;
                moves.push(Move { from, to });
                counts[k] += 1;
                log_moves(&moves)?;
            }
            let sums = counts.iter().zip(KINDS).filter(|(n, _)| **n > 0).map(|(n, (kind, _))| format!("{n} to {kind}"));
            println!(
                "Moved {} files. {}. Say undo to put them back.",
                moves.len(),
                sums.collect::<Vec<_>>().join(", ")
            );
        }
        "undo" => {
            let log = state().join("last-moves.json");
            let text = std::fs::read(&log).ok().context("There is no move to undo.")?;
            let all: serde_json::Value = serde_json::from_str(&decode(&text))?;
            let all = if all.is_array() { all } else { serde_json::json!([all]) };
            let mut n = 0;
            for m in serde_json::from_value::<Vec<Move>>(all)? {
                if m.to.exists() && !m.from.exists() {
                    move_to(&m.to, &m.from)?;
                    n += 1;
                }
            }
            std::fs::remove_file(log)?;
            println!("Put {n} item(s) back.");
        }
        "convert" => convert(&writable(existing()?)?, a.at(2), a)?,
        "delete" => {
            let p = writable(existing()?)?;
            let what = if p.is_dir() {
                format!("the folder {} and the {} files in it", p.display(), measure(&p).0)
            } else {
                format!("the file {}", p.display())
            };
            confirm(&format!("Move {what} to the Recycle Bin."), "files", a.exact(4))?;
            recycle(&p)?;
            println!("Moved to the Recycle Bin: {}", p.display());
        }
        _ => println!("{USAGE}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_places() {
        let home = std::env::var("USERPROFILE").unwrap();
        for p in [r"C:\Windows\System32\x.dll", r"C:\Program Files\a", r"C:\", r"D:\", "C:/windows/../Windows/a"] {
            assert!(writable(full(p).unwrap()).is_err(), "{p}");
        }
        for p in ["", r"\.ssh\id_rsa", r"\AppData\Local\x", r"\.claude\settings.json", r"\Desktop\..\.ssh\config"] {
            assert!(writable(full(&format!("{home}{p}")).unwrap()).is_err(), "{p}");
        }
        for p in ["config.json", r"state\approved\x", "crates", "workspace"] {
            assert!(writable(full(&root().join(p).to_string_lossy()).unwrap()).is_err(), "{p}");
        }
        assert!(writable(full("workspace/a.txt").unwrap()).is_ok());
        assert!(writable(full("notes/a.txt").unwrap()).is_ok());
        assert!(writable(full("workspace/../state/approved/x").unwrap()).is_err());
        assert!(full(r"\\?\C:\Windows\a").is_err());
        assert!(writable(full("Desktop/a.txt").unwrap()).is_ok());
    }
    #[test]
    fn secrets_and_programs() {
        for p in [r"C:\Users\a\.ssh\config", r"D:\x\GitHub-recovery-codes.txt", r"D:\k.kdbx", r"D:\a\Cookies"] {
            assert!(fits(SECRET, Path::new(p)), "{p}");
        }
        assert!(!fits(SECRET, Path::new(r"D:\Cookies recipe.txt")));
        assert!(fits(RUNNABLE, Path::new(r"D:\setup.EXE")) && !fits(RUNNABLE, Path::new(r"D:\a.txt")));
    }
    #[test]
    fn encodings() {
        assert_eq!(decode(b"\xEF\xBB\xBFhi"), "hi");
        assert_eq!(decode(b"\xFF\xFEh\0i\0"), "hi");
        assert_eq!(decode("café".as_bytes()), "café");
    }
}
