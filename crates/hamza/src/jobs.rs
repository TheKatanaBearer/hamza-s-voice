//! What Hamza does besides talking: reading something out, reminders, automations, choosing a voice, and starting
//! with Windows.
use crate::audio;
use crate::claude;
use crate::text::{sentences, speakable};
use crate::tts::{OUT_RATE, Synth, VOICES};
use anyhow::{Context, Result, bail};
use common::disp::{Disp, s};
use common::{Config, cut, root, state, workspace};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Stdio;
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::UI::Shell::{FOLDERID_Startup, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::MB_ICONEXCLAMATION;
use windows::core::HSTRING;

fn synth_aloud(text: &str) -> Result<()> {
    let mut synth = Synth::new(&Config::load()?)?;
    for sentence in sentences(&speakable(text)) {
        audio::play_all(&audio::speakers(), OUT_RATE, synth.render(sentence)?)?;
    }
    Ok(())
}
/// Say it in the assistant's own voice; Windows' built-in one only if that fails.
pub fn speak(text: &str) -> Result<()> {
    if synth_aloud(text).is_err() {
        Disp::create("SAPI.SpVoice")?.call("Speak", &[s(text)])?;
    }
    Ok(())
}
pub fn speak_input() -> Result<()> {
    let mut text = vec![];
    std::io::stdin().read_to_end(&mut text)?;
    speak(String::from_utf8_lossy(&text).trim_start_matches('\u{feff}'))
}

/// Hear every voice and pick one.
pub fn voices() -> Result<()> {
    let mut synth = Synth::new(&Config::load()?)?;
    loop {
        for name in VOICES {
            println!("{name}");
            synth.set_voice(name)?;
            let hello = synth.render("Hey, good to hear you. How's your day been so far?")?;
            audio::play_all(&audio::speakers(), OUT_RATE, hello)?;
        }
        print!("Type the one you like (for example F3), or just press Enter to hear them again: ");
        std::io::stdout().flush()?;
        let mut pick = String::new();
        if std::io::stdin().read_line(&mut pick)? == 0 {
            return Ok(());
        }
        let pick = pick.trim().to_uppercase();
        if VOICES.contains(&pick.as_str()) {
            let file = root().join("config.json");
            let mut cfg: Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
            cfg["voice"] = pick.clone().into();
            std::fs::write(file, serde_json::to_string_pretty(&cfg)? + "\n")?;
            println!("Saved. Hamza will use {pick} from now on.");
            return Ok(());
        }
    }
}

fn toast(title: &str, body: &str) -> Result<()> {
    let escape = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let x = XmlDocument::new()?;
    x.LoadXml(&HSTRING::from(format!(
        "<toast><visual><binding template='ToastGeneric'><text>{}</text><text>{}</text></binding></visual></toast>",
        escape(title),
        escape(body)
    )))?;
    // a name that Windows already knows; it shows nothing for an unknown one
    let app = HSTRING::from(r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe");
    ToastNotificationManager::CreateToastNotifierWithId(&app)?.Show(&ToastNotification::CreateToastNotification(&x)?)?;
    Ok(())
}

/// The file an id from Task Scheduler stands for. Ids are made of plain letters, digits and dashes only.
fn file(folder: &str, id: &str) -> Result<PathBuf> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        bail!("'{id}' is not an id");
    }
    Ok(state().join(folder).join(format!("{id}.json")))
}
fn read(f: &PathBuf) -> Result<Value> {
    let text = std::fs::read_to_string(f).with_context(|| format!("there is no {}", f.display()))?;
    Ok(serde_json::from_str(text.trim_start_matches('\u{feff}'))?)
}

/// Run by Task Scheduler when a reminder is due.
pub fn notify(id: &str) -> Result<()> {
    let f = file("reminders", id)?;
    let r = read(&f)?;
    std::fs::remove_file(f)?;
    let text = r["text"].as_str().unwrap_or("something");
    let _ = toast("Reminder", text);
    unsafe {
        let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(MB_ICONEXCLAMATION);
    }
    std::thread::sleep(std::time::Duration::from_millis(700));
    speak(&format!("Reminder: {text}"))
}

/// Run by Task Scheduler: one unattended run of Claude. Anything needing a yes is refused.
pub fn automation(id: &str) -> Result<()> {
    let a = read(&file("automations", id)?)?;
    let (name, prompt) = (a["name"].as_str().unwrap_or(id), a["prompt"].as_str().unwrap_or(""));
    let now = chrono::Local::now();
    let notes = std::fs::read_to_string(state().join("notes.md")).unwrap_or_default();
    let message = format!(
        "This is the scheduled automation '{name}', running unattended at {}. Your answer is read aloud.\n\
         What you know about the user:\n{notes}\n\nTask: {prompt}",
        now.format("%A %-d %B %Y %H:%M")
    );
    let mut child = claude::command(&Config::load()?.model)
        .env("VOICE_UNATTENDED", "1")
        .env_remove("VOICE_SESSION")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Claude Code did not start")?;
    child.stdin.take().context("no input")?.write_all(message.as_bytes())?;
    let done = child.wait_with_output()?;
    let mut out = String::from_utf8_lossy(&done.stdout).trim().to_string();
    if !done.status.success() {
        out = format!("The automation {name} failed. {out} {}", String::from_utf8_lossy(&done.stderr).trim());
    }
    let dir = workspace().join("automations");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(format!("{id} {}.md", now.format("%Y-%m-%d %H%M"))), &out)?;
    let _ = toast(name, cut(&out, 200));
    speak(&out)
}

/// Start Hamza when you sign in to Windows, or stop doing so.
pub fn autostart(on: bool) -> Result<()> {
    let startup = unsafe { PathBuf::from(SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_DEFAULT, None)?.to_string()?) };
    for name in ["Claude Voice", "Rafiq", "Hamza"] {
        // its earlier names, and the shortcut itself
        let _ = std::fs::remove_file(startup.join(format!("{name}.lnk")));
    }
    if !on {
        println!("Hamza will no longer start with Windows.");
        return Ok(());
    }
    let link = startup.join("Hamza.lnk");
    let l = Disp::create("WScript.Shell")?.obj("CreateShortcut", &[s(&link.to_string_lossy())])?;
    l.put("TargetPath", s(&root().join(r"bin\hamzaw.exe").to_string_lossy()))?;
    l.put("Arguments", s("--background"))?;
    l.put("WorkingDirectory", s(&root().to_string_lossy()))?;
    l.put("Description", s("Hamza"))?;
    l.call("Save", &[])?;
    println!("Hamza will start when you sign in.");
    Ok(())
}
