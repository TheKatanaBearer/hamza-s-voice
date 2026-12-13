//! C++ with MSVC.
//! check = compile with warnings; run = optimised, output captured; debug = AddressSanitizer; window = its own console
use crate::{Args, breaks, gate::confirm};
use anyhow::{Context, Result, bail};
use common::{NO_WINDOW, action_hash, cut, sha256_hex, workspace};
use fancy_regex::Regex;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf, absolute};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Programs that can touch files, processes, the registry or the network need a yes before they run.
const RISKY: &str = r#"(?i)\b(system|_popen|popen|_?w?exec[lv]p?e?|_?w?spawn[lv]p?e?|CreateProcess\w*|ShellExecute\w*|WinExec|remove_all|_?w?remove(?=\s*\(\s*["\w])|_?w?unlink|_?w?rmdir|rename|DeleteFile\w*|RemoveDirectory\w*|MoveFile\w*|SHFileOperation\w*|IFileOperation|Reg(Set|Delete|Create)\w*|ExitWindows\w*|InitiateSystemShutdown\w*|TerminateProcess|LoadLibrary\w*|GetProcAddress|SendInput|keybd_event|URLDownload\w*|WinHttp\w*|Internet(Open|Connect)\w*|socket|ofstream|fstream|_?w?fopen(_s)?|freopen(_s)?|CreateFile\w*|__asm|filesystem)\b"#;

fn risky_words(text: &str) -> BTreeSet<String> {
    let risky = Regex::new(RISKY).expect("a valid pattern");
    risky.find_iter(text).flatten().map(|m| m.as_str().to_string()).collect()
}

fn has_extension(p: &Path, any: &[&str]) -> bool {
    p.extension().is_some_and(|e| any.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn installer() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles(x86)").unwrap_or_default()).join(r"Microsoft Visual Studio\Installer")
}
fn visual_studio() -> Result<String> {
    let out = Command::new(installer().join("vswhere.exe"))
        .args(["-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64"])
        .args(["-property", "installationPath", "-utf8"])
        .creation_flags(NO_WINDOW)
        .output()
        .context("Visual Studio C++ tools were not found.")?;
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() {
        bail!("Visual Studio C++ tools were not found.");
    }
    Ok(path)
}

/// Read a pipe to its end on another thread, so that the program never waits for us.
fn drain(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = vec![];
        let _ = pipe.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

pub fn run(a: &Args) -> Result<()> {
    let (action, file, input) = (a.action(), a.at(1), a.at(2));
    if !matches!(action, "check" | "run" | "debug" | "window") {
        println!("usage: check|run|debug|window <file.cpp> [input text, \\n for new lines]");
        return Ok(());
    }
    let name = file.replace('/', r"\");
    let src = absolute(workspace().join(name.strip_prefix(r"workspace\").unwrap_or(&name)))?;
    if !has_extension(&src, &["cpp", "cc", "cxx", "c"]) || !src.is_file() {
        bail!("Not a C++ source file: {}", src.display());
    }
    let folder = src.parent().context("a folder")?;

    if action != "check" {
        let mut files: Vec<PathBuf> = std::fs::read_dir(folder)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && (*p == src || has_extension(p, &["h", "hpp", "hxx", "inl", "ipp"])))
            .collect();
        files.sort();
        let sources = files.iter().map(std::fs::read).collect::<std::io::Result<Vec<_>>>()?;
        let hits: BTreeSet<String> = sources.iter().flat_map(|s| risky_words(&String::from_utf8_lossy(s))).collect();
        if !hits.is_empty() {
            // The source hash is part of the request, so a yes covers only this version of the code.
            let version = action_hash("src", &sources.iter().map(|s| sha256_hex(s)).collect::<Vec<_>>());
            let what = format!(
                "Run {}, a program that may change files, start programs or use the network. It uses {}.",
                src.file_name().unwrap_or_default().to_string_lossy(),
                hits.into_iter().collect::<Vec<_>>().join(", ")
            );
            confirm(&what, "code", vec![action.into(), file.into(), input.into(), version])?;
        }
    }

    let out = workspace().join("build");
    std::fs::create_dir_all(&out)?;
    let stem = src.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let (exe, env, cmd) =
        (out.join(format!("{stem}.exe")), out.join(format!("{stem}.env")), out.join(format!("{stem}.build.cmd")));
    let options = if action == "debug" { "/Od /Zi /MD /fsanitize=address" } else { "/O2" };
    let standard = if has_extension(&src, &["c"]) { "/std:c17" } else { "/std:c++20 /EHsc" };
    let dir = format!(r"{}\\", out.display()); // a doubled backslash, or it would escape the quote after it
    let script = [
        "@chcp 65001 >nul".to_string(),
        format!("@set \"PATH=%PATH%;{}\"", installer().display()),
        format!("@call \"{}\\VC\\Auxiliary\\Build\\vcvars64.bat\" >nul", visual_studio()?),
        format!(
            "@cl /nologo /W4 /utf-8 {standard} {options} /Fe\"{}\" /Fo\"{dir}\" /Fd\"{dir}\" \"{}\" /link /INCREMENTAL:NO",
            exe.display(),
            src.display()
        ),
        "@if errorlevel 1 exit /b 1".into(),
        format!("@set PATH>\"{}\"", env.display()),
    ];
    std::fs::write(&cmd, script.join("\r\n"))?;
    let build = Command::new("cmd.exe").arg("/c").arg(&cmd).creation_flags(NO_WINDOW).output()?;
    let log = String::from_utf8_lossy(&[build.stdout, build.stderr].concat()).trim().to_string();
    if !build.status.success() {
        println!("COMPILE FAILED\n{log}");
        std::process::exit(1);
    }
    if log.contains("warning") {
        println!("Compiled with warnings:\n{log}");
    } else {
        println!("Compiled.");
    }
    match action {
        "check" => return Ok(()),
        "window" => {
            const NEW_CONSOLE: u32 = 0x10;
            let line = format!("/k \"\"{}\"\"", exe.display());
            Command::new("cmd.exe").raw_arg(line).current_dir(folder).creation_flags(NEW_CONSOLE).spawn()?;
            println!("Running in its own window.");
            return Ok(());
        }
        _ => {}
    }

    let saved = String::from_utf8_lossy(&std::fs::read(&env)?).into_owned();
    let path = saved.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|x| x.1));
    let mut program = Command::new(&exe);
    program.current_dir(folder).creation_flags(NO_WINDOW);
    program.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(p) = path {
        program.env("PATH", p);
    }
    let mut child = program.spawn()?;
    let (stdout, stderr) = (drain(child.stdout.take().unwrap()), drain(child.stderr.take().unwrap()));
    let mut stdin = child.stdin.take().unwrap();
    if !input.is_empty() {
        let text = breaks(input, "\n") + "\n";
        std::thread::spawn(move || stdin.write_all(text.as_bytes()));
    } else {
        drop(stdin);
    }
    let end = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break Some(s);
        }
        if Instant::now() > end {
            let _ = child.kill();
            child.wait()?;
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (o, e) = (stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default());
    println!("OUTPUT:\n{}{}", cut(&o, 8000), if o.chars().count() > 8000 { "\n[cut]" } else { "" });
    if !e.is_empty() {
        println!("ERRORS:\n{}", cut(&e, 5000));
    }
    match status {
        Some(s) => println!("Exit code {}.", s.code().unwrap_or(-1)),
        None => println!("Stopped after 20 seconds (endless loop, or waiting for input?)."),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn programs_that_need_a_yes() {
        for code in ["system(\"dir\");", "std::ofstream f;", "remove(\"a.txt\");", "#include <filesystem>", "CreateProcessW("] {
            assert!(!risky_words(code).is_empty(), "{code}");
        }
        for code in ["std::cout << 1;", "v.erase(std::remove_if(a, b, c));", "int systems = 2;"] {
            assert!(risky_words(code).is_empty(), "{code}");
        }
    }
}
