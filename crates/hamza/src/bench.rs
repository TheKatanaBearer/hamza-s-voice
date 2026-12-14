//! Trying Hamza out without a person, a microphone or any sound. These were the test scripts in workspace/*.py.
//!
//! ```text
//! hamza bench stt FILE.wav ...   what speech recognition makes of recordings, and how fast
//! hamza bench tts [VOICE]        how fast the voice is, and whether its words can be recognised again
//! hamza bench near               quick answers such as "yes", in a quiet and in a noisy room
//! hamza bench hear FILE.wav      what the whole listening side makes of a long recording
//! hamza bench devices            open the real microphone and speakers for three seconds, silently
//! hamza bench talk [LINES]       a made-up person has a conversation with the real assistant
//! hamza bench screen             the real orb (bottom left) and tray icon for some seconds, switched off and on by clicks
//! hamza bench orb FOLDER         pictures of the orb in every state
//! hamza bench hands [FILE.mp4]   the hands in a video, or from the real camera for ten seconds; the mouse is left alone
//! ```
use crate::assistant::{Assistant, Mode};
use crate::eye::Sight;
use crate::orb::{Painter, State, View};
use crate::tts::{OUT_RATE, Synth, VOICES, resample};
use crate::voice::{MIC_RATE, Room, Voice, read_wav};
use crate::{Event, now};
use anyhow::{Result, bail};
use common::Config;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

fn pause(seconds: f64) {
    std::thread::sleep(Duration::from_secs_f64(seconds));
}
fn plain(text: &str) -> String {
    let t: String = text.to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == ' ').collect();
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}
/// These words in somebody's voice, at the microphone's rate and this loud.
fn person(synth: &mut Synth, text: &str, level: f32) -> Result<Vec<f32>> {
    let a = resample(&synth.render(text)?, OUT_RATE, MIC_RATE);
    let loud = (a.iter().map(|x| x * x).sum::<f32>() / a.len() as f32).sqrt();
    Ok(a.iter().map(|x| x / loud * level).collect())
}
fn other_voice(cfg: &Config) -> Result<Synth> {
    let mut s = Synth::new(cfg)?;
    s.set_voice(if cfg.voice == "F4" { "M1" } else { "F4" })?;
    Ok(s)
}

fn stt(files: &[String]) -> Result<()> {
    let t = Instant::now();
    let asr = crate::voice::recognizer()?;
    println!("loaded in {:.1}s", t.elapsed().as_secs_f64());
    for f in files {
        let a = read_wav(f.as_ref())?;
        let (t, s) = (Instant::now(), asr.create_stream());
        s.accept_waveform(MIC_RATE as i32, &a);
        asr.decode(&s);
        let text = s.get_result().map(|r| r.text).unwrap_or_default();
        println!("{:.1}s of sound in {:.2}s: {}", a.len() as f64 / MIC_RATE as f64, t.elapsed().as_secs_f64(), text.trim());
    }
    Ok(())
}

fn tts(voice: Option<&String>) -> Result<()> {
    let cfg = Config::load()?;
    let t = Instant::now();
    let mut synth = Synth::new(&cfg)?;
    println!("loaded in {:.1}s", t.elapsed().as_secs_f64());
    let asr = crate::voice::recognizer()?;
    synth.render("Warming up.")?;
    for name in VOICES.into_iter().filter(|v| voice.is_none_or(|w| w == v)) {
        synth.set_voice(name)?;
        let text = "Your battery's at fifty percent, so you've got a little over an hour. Want me to remind you to plug in?";
        let t = Instant::now();
        let a = synth.render(text)?;
        let (made, long) = (t.elapsed().as_secs_f64(), a.len() as f64 / OUT_RATE as f64);
        let s = asr.create_stream();
        s.accept_waveform(MIC_RATE as i32, &resample(&a, OUT_RATE, MIC_RATE));
        asr.decode(&s);
        let heard = s.get_result().map(|r| r.text).unwrap_or_default();
        println!("{name}: {long:.1}s of speech in {made:.2}s ({:.1}x real time), heard as: {}", long / made, heard.trim());
    }
    Ok(())
}

fn near() -> Result<()> {
    let cfg = Config::load()?;
    let mut who = other_voice(&cfg)?;
    for noise in [0.001, 0.012] {
        let (send, inbox) = channel();
        let room = Room { noise, ..Default::default() };
        let v = Voice::new(&cfg, send, Some(room))?;
        pause(2.0);
        let (mut right, mut all) = (0, 0);
        for text in ["Yes.", "No.", "Stop.", "Restart my PC.", "Mute it.", "What's the weather like tomorrow?"] {
            let a = person(&mut who, text, 0.06)?;
            let long = a.len() as f64 / MIC_RATE as f64;
            v.simulated.as_ref().unwrap().speech.lock().unwrap().extend(a);
            let got = match inbox.recv_timeout(Duration::from_secs_f64(long + 4.0)) {
                Ok(Event::Said(t, _)) => t,
                _ => "(missed)".into(),
            };
            all += 1;
            right += (plain(&got) == plain(text)) as i32;
            println!("   noise {noise}: {text:?} heard as {got:?}");
        }
        println!("noise {noise}: {right} of {all} right");
        v.shut();
    }
    Ok(())
}

fn hear(file: &str) -> Result<()> {
    let (send, inbox) = channel();
    let v = Voice::new(&Config::load()?, send, Some(Room::default()))?;
    let sound = read_wav(file.as_ref())?;
    let (began, long) = (now(), sound.len() as f64 / MIC_RATE as f64);
    v.simulated.as_ref().unwrap().speech.lock().unwrap().extend(sound);
    while now() < began + long + 3.0 {
        if let Ok(Event::Said(t, at)) = inbox.recv_timeout(Duration::from_millis(100)) {
            println!("{:5.1}  {t}", at - began);
        }
    }
    v.shut();
    Ok(())
}

fn devices() -> Result<()> {
    use std::sync::{Arc, Mutex};
    let Some(u) = crate::audio::choose(&Config::load()?.listen_on, None) else { bail!("no microphone") };
    let speakers: Vec<String> = u.speakers.iter().map(|s| s.name()).collect();
    println!("microphone: {}\nspeakers, the first that works: {}", u.mic.name(), speakers.join(", "));
    let (heard, played) = (Arc::new(Mutex::new((0, 0f32))), Arc::new(Mutex::new(0)));
    let (h, p) = (heard.clone(), played.clone());
    let out = crate::audio::play(u.speakers.first(), OUT_RATE, OUT_RATE / 100, move |b| *p.lock().unwrap() += b.len(), || println!("speakers lost"))?;
    let take = move |a: &[f32]| {
        let mut h = h.lock().unwrap();
        *h = (h.0 + a.len(), a.iter().fold(h.1, |m, x| m.max(x.abs())));
    };
    let mic = crate::audio::record(&u.mic, MIC_RATE, take, || println!("microphone lost"))?;
    pause(3.0);
    let (n, peak) = *heard.lock().unwrap();
    println!("heard {:.2}s (peak {peak:.4}), played {:.2}s of silence", n as f64 / MIC_RATE as f64, *played.lock().unwrap() as f64 / OUT_RATE as f64);
    println!("delay: speakers {:.0} ms, microphone {:.0} ms", out.latency * 1000.0, mic.latency * 1000.0);
    Ok(())
}

/// Lines for the made-up person. "~" at the start: talk over Hamza. "!": no reaction is expected.
fn talk(lines: &[String]) -> Result<()> {
    let cfg = Config::load()?;
    let script: Vec<String> = if lines.is_empty() {
        [
            "!I think we should order some pizza tonight.",
            "Hamza, you there?",
            "What's the battery at?",
            "Tell me a story about a small boat, please.",
            "~Stop.",
            "Make a file called banana dot T X T in your workspace folder.",
            "Delete that file.",
            "?No.",
            "Delete the banana file now.",
            "?Yes.",
            "Tell me another story, about a lighthouse.",
            "~Wait, hold on a second.",
            "Goodbye.",
            "!Did you see the match yesterday?",
            "Hey Hamza, what time is it?",
            "Turn yourself off.",
        ]
        .map(String::from)
        .to_vec()
    } else {
        lines.to_vec()
    };
    let mut who = other_voice(&cfg)?;
    let audio = script
        .iter()
        .map(|l| person(&mut who, l.trim_start_matches(['!', '~', '?']), 0.06))
        .collect::<Result<Vec<_>>>()?;
    drop(who);
    let room = Room { noise: 0.002, ..Default::default() };
    let mut a = Assistant::new(cfg, Mode { background: true, simulated: Some(room), ..Default::default() })?;
    let status = a.status.clone();
    std::thread::spawn(move || {
        let v = status.voice.clone().unwrap();
        pause(3.0);
        for (line, sound) in script.iter().zip(audio) {
            let (kind, until) = (line.chars().next().unwrap_or(' '), now() + 60.0);
            let mut quiet = 0;
            match kind {
                // in the middle of what it is saying
                '~' => {
                    while !v.speaking() && now() < until {
                        pause(0.02);
                    }
                    pause(2.5);
                }
                // after the question has been asked
                '?' => {
                    while (status.doing() != Some(State::Asking) || v.speaking()) && now() < until {
                        pause(0.05);
                    }
                    pause(0.5);
                }
                _ => {
                    while quiet < 24 && now() < until {
                        quiet = if v.speaking() || v.user_talking() || status.doing().is_some() { 0 } else { quiet + 1 };
                        pause(0.05);
                    }
                }
            }
            let (long, talking) = (sound.len() as f64 / MIC_RATE as f64, v.speaking());
            v.simulated.as_ref().unwrap().speech.lock().unwrap().extend(sound);
            pause(long);
            let end = now();
            if kind == '~' {
                pause(0.3);
                println!("[talked over it (it was speaking: {talking}); went quiet: {}]", v.paused() || !v.speaking());
                continue;
            }
            while v.last_sound.get() < end && now() < end + if kind == '!' { 4.0 } else { 15.0 } {
                pause(0.01);
            }
            let after = v.last_sound.get() - end;
            let (answered, expected) = (after > 0.0, kind != '!');
            let what = if answered { format!("voice after {after:.1}s") } else { "no reaction".into() };
            println!("[{} {line:?}: {what}]", if answered == expected { "OK " } else { "BAD" });
        }
    });
    a.run()
}

fn orb(folder: &str) -> Result<()> {
    let states = [
        State::Off, State::Asleep, State::Missed, State::Faint, State::Listening, State::Hearing, State::Thinking, State::Working,
        State::Asking, State::Speaking,
    ];
    let words = "Remind me in twenty minutes to check the oven, and after that tell me what the weather will be like \
                 tomorrow in the afternoon, because I want to go for a walk with everybody";
    let mut sheet: Vec<u8> = vec![];
    let (mut w, mut h) = (0, 0);
    for (state, sight) in states.into_iter().zip([Sight::Off, Sight::Looking, Sight::Following, Sight::Fist].into_iter().cycle()) {
        let mut p = Painter::new(1.25, false)?;
        let text = if state == State::Hearing { words } else { "What's the weather?" };
        let v = View { state, text: text.into(), left: 0.6, level: 0.08, sight, ..Default::default() };
        let mut im = p.frame(&v, 0.0, false);
        for k in 1..60 {
            im = p.frame(&v, k as f32 / 24.0, false);
        }
        (w, h) = (im.w, h + im.h);
        // on a light grey background, the bottom row first as BMP wants it
        let rows: Vec<u8> = im
            .pixels
            .chunks(im.w)
            .rev()
            .flat_map(|r| r.iter().flat_map(|p| [2, 1, 0].map(|k| (p[k] * p[3] + 205.0 * (1.0 - p[3])) as u8).into_iter().chain([0])))
            .collect();
        sheet = [rows, sheet].concat();
    }
    let mut bmp = b"BM".to_vec();
    bmp.extend((54 + sheet.len() as u32).to_le_bytes());
    bmp.extend([0u32, 54, 40, w as u32, h as u32].map(u32::to_le_bytes).concat());
    bmp.extend([1u16, 32].map(u16::to_le_bytes).concat());
    bmp.extend([0u8; 24]);
    bmp.extend(sheet);
    let f = std::path::Path::new(folder).join("orb.bmp");
    std::fs::write(&f, bmp)?;
    println!("{}", f.display());
    Ok(())
}

fn screen() -> Result<()> {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;
    let simulated = Some(Room::default());
    let a = Assistant::new(Config::load()?, Mode { background: true, simulated, ..Default::default() })?;
    let (switch, tray) = crate::show(&a.status, Some("bottom-left".into()), true)?;
    pause(3.0);
    let click = |class, msg, lp| -> Result<()> {
        unsafe {
            // this program's own window, not that of a Hamza that is really running
            let mut h = None;
            loop {
                h = Some(FindWindowExW(None, h, class, None)?);
                let mut owner = 0;
                GetWindowThreadProcessId(h.unwrap(), Some(&mut owner));
                if owner == std::process::id() {
                    break;
                }
            }
            PostMessageW(h, msg, WPARAM(0), LPARAM(lp))?;
        }
        pause(2.0);
        let v = a.status.voice.as_ref().unwrap();
        println!("clicked: off {}, state {:?}, microphone open {}", switch.is_off(), switch.view().state, v.active());
        Ok(())
    };
    // choose the first thing the orb's menu offers, then close the menu without choosing
    for keys in [&[0x28, 0x0D][..], &[0x28, 0x0D], &[0x1B]] {
        std::thread::spawn(move || unsafe {
            pause(1.0);
            let mut menu = None;
            while let Ok(m) = FindWindowExW(None, menu, w!("#32768"), None) {
                menu = Some(m);
                let mut owner = 0;
                GetWindowThreadProcessId(m, Some(&mut owner));
                if owner == std::process::id() {
                    for &k in keys {
                        let _ = PostMessageW(Some(m), WM_KEYDOWN, WPARAM(k), LPARAM(0));
                    }
                    return;
                }
            }
            println!("no menu");
        });
        click(w!("HamzaOrb"), WM_LBUTTONUP, 0)?;
    }
    for _ in 0..2 {
        click(w!("HamzaTray"), WM_APP + 1, WM_LBUTTONUP as isize)?;
    }
    switch.toggle_orb();
    pause(1.0);
    if let Some(t) = tray {
        t.remove();
    }
    Ok(())
}

fn hands(file: Option<&String>) -> Result<()> {
    use crate::camera::{self, Camera, Frame};
    let cfg = Config::load()?;
    let mut finder = crate::hands::Finder::new()?;
    let mut camera = match file {
        Some(f) => Camera::file(f.as_ref())?,
        None => {
            println!("cameras: {}", camera::names()?.join(", "));
            Camera::open(cfg.camera.as_deref())?
        }
    };
    println!("{}, {:?}", camera.name, camera.size());
    // on a made-up screen
    let picture = (camera.size().0 as f32, camera.size().1 as f32);
    let mut at = (640.0, 360.0);
    let mut pointer = crate::pointer::Pointer::new((1280.0, 720.0), picture, cfg.hand_speed, at);
    let (began, mut f, mut n, mut busy, mut slowest) = (Instant::now(), Frame::default(), 0, 0.0, 0f64);
    while (file.is_some() || began.elapsed().as_secs() < 10) && camera.read(&mut f)? {
        let t = Instant::now();
        let found = finder.look(&f)?;
        let took = t.elapsed().as_secs_f64() * 1000.0;
        (n, busy, slowest) = (n + 1, busy + took, slowest.max(took));
        let time = if file.is_some() { 1000.0 + n as f64 / 30.0 } else { now() };
        for act in pointer.step(&found, at, time) {
            match act {
                crate::pointer::Act::Move(x, y) => at = (x, y),
                a => println!("{n:4}  {a:?} at {:.0} {:.0}", at.0, at.1),
            }
        }
        if n % 5 == 0 {
            let light = f.pixels.iter().map(|p| p[1] as u64).sum::<u64>() / f.pixels.len() as u64;
            let show = |h: &crate::hands::Hand| {
                format!("{} at {:.2} {:.2}, open {:.2}, index {:.2} others {:.2} tip {:.2}", if h.right { "right" } else { "left" }, h.x, h.y, h.open, h.index, h.others, h.tip)
            };
            println!("{n:4}  light {light:3}  cursor {:4.0} {:3.0}  {}", at.0, at.1, found.iter().map(show).collect::<Vec<_>>().join("  |  "));
        }
    }
    let rate = n as f64 / began.elapsed().as_secs_f64();
    println!("{n} pictures, {rate:.0} a second; finding hands took {:.0} ms each, {slowest:.0} at most", busy / n.max(1) as f64);
    Ok(())
}

pub fn run(args: &[String]) -> Result<()> {
    match args.first().map_or("", |s| s) {
        "stt" => stt(&args[1..]),
        "tts" => tts(args.get(1)),
        "near" => near(),
        "hear" if args.len() == 2 => hear(&args[1]),
        "devices" => devices(),
        "talk" => talk(&args[1..]),
        "screen" => screen(),
        "orb" => orb(args.get(1).map_or(".", |s| s)),
        "hands" => hands(args.get(1)),
        _ => bail!("usage: hamza bench stt FILE.wav ... | tts [VOICE] | near | hear FILE.wav | devices | talk [LINES] | screen | orb FOLDER | hands [FILE.mp4]"),
    }
}
