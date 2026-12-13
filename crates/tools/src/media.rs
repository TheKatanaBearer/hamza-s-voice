//! Media.
use crate::{Args, files::known_folder};
use anyhow::{Result, bail};
use common::win;
use std::path::{Path, PathBuf};
use std::{thread::sleep, time::Duration};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as Sessions, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, w};

const PLAY_PAUSE: u16 = 0xB3;

/// What media apps report as playing right now (the same source as the Windows volume flyout).
fn playing(pause: bool) -> Result<Vec<String>> {
    let mut out = vec![];
    for x in Sessions::RequestAsync()?.join()?.GetSessions()? {
        if x.GetPlaybackInfo()?.PlaybackStatus()? != Status::Playing {
            continue;
        }
        if pause {
            let _ = x.TryPauseAsync()?.join();
        }
        let (mut title, mut artist) = (String::new(), String::new());
        if let Ok(i) = x.TryGetMediaPropertiesAsync().and_then(|i| i.join()) {
            title = i.Title().unwrap_or_default().to_string();
            artist = i.Artist().unwrap_or_default().to_string();
        }
        out.push(match (title.is_empty(), artist.is_empty()) {
            (true, _) => "untitled".into(),
            (_, true) => title,
            _ => format!("{title} by {artist}"),
        });
    }
    Ok(out)
}

/// Open files in a Store app as if picked in Explorer, which also grants the app access to them.
fn open_in_store_app(app: &str, files: &[PathBuf]) -> Result<()> {
    common::disp::init();
    unsafe {
        let mut ids: Vec<*const ITEMIDLIST> = vec![];
        for f in files {
            let mut id: *mut ITEMIDLIST = std::ptr::null_mut();
            if SHParseDisplayName(&HSTRING::from(f.as_path()), None, &mut id, 0, None).is_ok() {
                ids.push(id);
            }
        }
        let opened = (|| -> Result<()> {
            let items = SHCreateShellItemArrayFromIDLists(&ids)?;
            let manager: IApplicationActivationManager = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_ALL)?;
            manager.ActivateForFile(&HSTRING::from(app), &items, w!("open"))?;
            Ok(())
        })();
        ids.iter().for_each(|id| CoTaskMemFree(Some(id.cast())));
        opened
    }
}

fn songs(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            songs(&p, out);
        } else if p.extension().is_some_and(|x| {
            ["mp3", "m4a", "flac", "wav", "wma", "aac", "ogg"].iter().any(|k| x.eq_ignore_ascii_case(k))
        }) {
            out.push(p);
        }
    }
}

pub fn run(a: &Args) -> Result<()> {
    let action = a.action();
    let key = |code| win::chord(&[code]);
    match action {
        "playpause" | "next" | "previous" => {
            key(match action {
                "next" => 0xB0,
                "previous" => 0xB1,
                _ => PLAY_PAUSE,
            })?;
            println!("Sent {action}.");
        }
        "pause" | "stop" | "now" => {
            let n = playing(action != "now")?;
            match (n.is_empty(), action) {
                (true, _) => println!("Nothing is playing."),
                (_, "now") => println!("Playing: {}", n.join("; ")),
                _ => println!("Paused: {}", n.join("; ")),
            }
        }
        "play" => {
            let n = playing(false)?;
            if n.is_empty() {
                key(PLAY_PAUSE)?;
                println!("Sent play.");
            } else {
                println!("Already playing: {}", n.join("; "));
            }
        }
        "folder" => {
            let p = if a.at(1).is_empty() { known_folder(&FOLDERID_Music)? } else { PathBuf::from(a.at(1)) };
            let mut f = vec![];
            songs(&p, &mut f);
            f.sort();
            if f.is_empty() {
                bail!("No music files in {}.", p.display());
            }
            if a.at(2).eq_ignore_ascii_case("shuffle") {
                fastrand::shuffle(&mut f);
            }
            // Media Player is sandboxed and cannot open files listed in a playlist, so hand it the songs themselves.
            f.truncate(300);
            open_in_store_app("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic", &f)?;
            for _ in 0..12 {
                sleep(Duration::from_secs(1));
                let now = playing(false)?;
                if !now.is_empty() {
                    println!("Playing {} track(s) from {}. Now: {}", f.len(), p.display(), now.join("; "));
                    return Ok(());
                }
            }
            bail!("Media Player was opened, but nothing started playing within 12 seconds.");
        }
        _ => println!(
            "usage: play | pause | next | previous | now | folder [path] [shuffle]   (YouTube: browser play <words>)"
        ),
    }
    Ok(())
}
