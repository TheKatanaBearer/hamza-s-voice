//! Clipboard.
use crate::{Args, breaks, gate::confirm, ui::*, windows_by_name::focus_named};
use anyhow::{Result, anyhow, bail};
use clipboard_win::{formats, get_clipboard, is_format_avail, set_clipboard};
use common::win;
use std::{thread::sleep, time::Duration};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;

fn text() -> String {
    get_clipboard(formats::Unicode).unwrap_or_default()
}
fn set(t: &str) -> Result<()> {
    set_clipboard(formats::Unicode, t).map_err(|e| anyhow!("The clipboard is busy: {e}"))
}

pub fn run(a: &Args) -> Result<()> {
    match a.action() {
        "read" => {
            let t = text();
            let files: Vec<String> = get_clipboard(formats::FileList).unwrap_or_default();
            if !t.is_empty() {
                println!("{t}");
            } else if !files.is_empty() {
                println!("Files: {}", files.join(", "));
            } else if is_format_avail(formats::CF_BITMAP) {
                println!("The clipboard holds an image.");
            } else {
                println!("The clipboard is empty.");
            }
        }
        "set" => {
            set(&breaks(a.at(1), "\r\n"))?;
            println!("On the clipboard.");
        }
        "copy" => {
            win::dpi_aware();
            if let Some(w) = &a.window {
                focus_named(w)?;
            }
            if is_terminal(&target()) {
                bail!("The active window is a terminal, where Ctrl+C would stop the program.");
            }
            let before = unsafe { GetClipboardSequenceNumber() };
            send_combo("ctrl+c")?;
            sleep(Duration::from_millis(400));
            if unsafe { GetClipboardSequenceNumber() } == before {
                bail!("Nothing was copied. Is something selected?");
            }
            println!("Copied: {}", text());
        }
        "paste" => {
            win::dpi_aware();
            if let Some(h) = a.hwnd(2) {
                focus_approved(h)?;
            } else if let Some(w) = &a.window {
                focus_named(w)?;
            }
            let t = target();
            let given = a.at(1);
            let body = if given.is_empty() { text() } else { breaks(given, "\r\n") };
            if is_terminal(&t) {
                let exact = vec!["paste".into(), body.clone(), t.handle.to_string()];
                confirm(&format!("Paste into '{}': {body}", t.title), "clip", exact)?;
            }
            if !given.is_empty() {
                set(&body)?;
            }
            send_combo("ctrl+v")?;
            println!("Pasted into '{}'.", t.title);
        }
        _ => println!("usage: read | set <text> | copy | paste [text]"),
    }
    Ok(())
}
