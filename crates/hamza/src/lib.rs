//! Hamza: a spoken conversation with Claude Code, which controls the PC through the helper tools.
//!
//! ```text
//! hamza                 talk to it, with the conversation in this window
//! hamza --text          type instead of talking (same tools, same confirmations)
//! hamzaw --background   no window; waits until it hears "Hamza" (what start.cmd and Windows sign-in use)
//! hamza voices          hear every voice and pick one
//! hamza speak           say the text on standard input
//! hamza autostart on    start with Windows, or `off`
//! ```
pub mod assistant;
pub mod audio;
pub mod background;
pub mod bench;
pub mod camera;
pub mod claude;
pub mod eye;
pub mod hands;
pub mod jobs;
pub mod menu;
pub mod orb;
pub mod pointer;
pub mod text;
pub mod tray;
pub mod tts;
pub mod voice;

use anyhow::{Result, bail};
use assistant::{Assistant, Mode, Status};
use background::Switch;
use common::{Config, state};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;
use tray::Tray;

/// What can happen during a conversation. The number is the Claude process it came from.
#[derive(Debug)]
pub enum Event {
    /// The user said this, starting at this time.
    Said(String, f64),
    Text(String, u64),
    BlockEnd(u64),
    Tool(serde_json::Value, u64),
    Result(serde_json::Value, u64),
    Dead(u64),
}

/// Seconds on a clock that never jumps. It starts at 1000, so that 0 means long ago.
pub fn now() -> f64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    1000.0 + START.elapsed().as_secs_f64()
}

static LOG: Mutex<Option<File>> = Mutex::new(None);
/// One line for the window, or for the log when there is none.
pub fn print(line: &str) {
    match LOG.lock().unwrap().as_mut() {
        Some(f) => drop(writeln!(f, "{line}")),
        None => drop(writeln!(std::io::stdout(), "{line}")),
    }
}
/// Without a window, keep a small log instead.
fn start_log() -> Result<()> {
    const MOST: u64 = 200_000;
    let path = state().join("assistant.log");
    std::fs::create_dir_all(state())?;
    if let Ok(mut f) = File::open(&path) {
        let size = f.metadata()?.len();
        if size > MOST {
            let mut end = vec![];
            f.seek(SeekFrom::Start(size - MOST))?;
            f.read_to_end(&mut end)?;
            let line = end.iter().position(|&b| b == b'\n').map_or(0, |n| n + 1);
            std::fs::write(&path, &end[line..])?;
        }
    }
    *LOG.lock().unwrap() = Some(std::fs::OpenOptions::new().create(true).append(true).open(path)?);
    std::panic::set_hook(Box::new(|p| print(&format!("   (problem: {p})"))));
    print(&format!("--- started {}", chrono::Local::now().format("%Y-%m-%d %H:%M")));
    Ok(())
}

fn converse(args: &[String]) -> Result<()> {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let mode = Mode { text: has("--text"), background: has("--background"), hello: has("--hello"), simulated: None };
    let (text, quiet) = (mode.text, mode.background);
    if quiet {
        start_log()?;
    }
    let cfg = Config::load()?;
    if !text && !background::only_copy() {
        print(&format!("{0} is already on. Just say \"{0}\".", text::NAME));
        return Ok(());
    }
    let place = cfg.orb_place();
    let mut a = Assistant::new(cfg, mode)?;
    let tray = if text { None } else { show(&a.status, place, quiet)?.1 };
    if quiet {
        print(&format!("ready {}", chrono::Local::now().format("%H:%M:%S")));
    }
    let done = a.run();
    eye::let_go();
    if let Some(t) = tray {
        t.remove();
    }
    done
}

/// The orb, the tray icon if asked for, and whatever looks after the microphone.
fn show(status: &Arc<Status>, place: Option<String>, with_tray: bool) -> Result<(Arc<Switch>, Option<Arc<Tray>>)> {
    dpi_aware();
    let switch = Switch::new(status.clone(), place.is_some());
    let tray = if with_tray { Some(Arc::new(Tray::new(switch.clone(), quit)?)) } else { None };
    let (s, shown) = (switch.clone(), switch.clone());
    std::thread::spawn(move || {
        let view = || shown.orb_shown().then(|| shown.view());
        if let Err(e) = orb::run(&place.unwrap_or("bottom-right".into()), view, move || menu::open(&s)) {
            print(&format!("   (orb problem: {e:#})"));
        }
    });
    let s = switch.clone();
    std::thread::spawn(move || background::log_phases(&s));
    let (st, cfg) = (status.clone(), Config::load()?);
    std::thread::spawn(move || {
        eye::run(st.eye.clone(), cfg, || {
            if let Some(v) = &st.voice {
                v.say("I can't get a picture from the camera, so I turned it off.");
            }
        })
    });
    let (status, s, icon) = (status.clone(), switch.clone(), tray.clone());
    std::thread::spawn(move || background::supervise(&status, &s, icon.as_deref()));
    Ok((switch, tray))
}

fn quit() {
    eye::let_go();
    std::process::exit(0);
}
fn dpi_aware() {
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// The whole program, with or without a window.
pub fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let word = |n: usize| args.get(n).map_or("", |s| s);
    let done = match word(0) {
        "speak" => jobs::speak_input(),
        "voices" => jobs::voices(),
        "notify" => jobs::notify(word(1)),
        "automation" => jobs::automation(word(1)),
        "autostart" => match word(1) {
            "on" | "" => jobs::autostart(true),
            "off" => jobs::autostart(false),
            _ => Err(anyhow::anyhow!("usage: hamza autostart on|off")),
        },
        "bench" => bench::run(&args[1..]),
        w if w.is_empty() || w.starts_with("--") => converse(&args),
        w => (|| bail!("'{w}' is not something Hamza can do. Try: --text, voices, speak, autostart on|off"))(),
    };
    if let Err(e) = &done {
        print(&format!("ERROR: {e:#}"));
    }
    // the sound library's background threads have nothing left to save
    std::process::exit(done.is_err() as i32);
}
