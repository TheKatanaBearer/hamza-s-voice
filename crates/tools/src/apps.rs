//! Apps and windows.
use crate::{Args, files, gate::confirm, windows_by_name::*};
use anyhow::{Result, bail};
use common::disp::{Disp, i, s};
use common::win;
use regex::Regex;
use std::{thread::sleep, time::Duration};
use windows::Win32::UI::WindowsAndMessaging::{SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE};

const USAGE: &str = "usage: open|close|switch|minimize|maximize|restore|find <name> | list";

/// Everything in the Start menu, as (name, id).
fn installed() -> Result<Vec<(String, String)>> {
    let items = Disp::create("Shell.Application")?.obj("NameSpace", &[s("shell:AppsFolder")])?.obj("Items", &[])?;
    let n = items.num("Count").unwrap_or(0.0) as i32;
    Ok((0..n).filter_map(|k| items.obj("Item", &[i(k)]).ok()).map(|x| (x.text("Name"), x.text("Path"))).collect())
}

fn find_app(name: &str) -> Result<Vec<(String, String)>> {
    let full = full_name(name);
    let bare = |x: &str| x.chars().filter(|c| c.is_alphanumeric() || *c == '_').collect::<String>();
    let squeezed = bare(&full);
    let all = installed()?;
    let tests: [&dyn Fn(&str) -> bool; 4] = [
        &|x| x == full,
        &|x| x.starts_with(&full),
        &|x| x.contains(&full),
        &|x| !squeezed.is_empty() && bare(x).contains(&squeezed),
    ];
    for fits in tests {
        let mut m: Vec<_> = all.iter().filter(|(n, _)| fits(&n.to_lowercase())).cloned().collect();
        if !m.is_empty() {
            m.sort_by_key(|(n, _)| n.chars().count());
            return Ok(m);
        }
    }
    Ok(vec![])
}

pub fn run(a: &Args) -> Result<()> {
    let (action, name) = (a.action(), a.at(1));
    if !matches!(action, "open" | "close" | "switch" | "minimize" | "maximize" | "restore" | "find" | "list") {
        println!("{USAGE}");
        return Ok(());
    }
    if action != "list" && name.is_empty() {
        bail!("Give an app name.");
    }
    match action {
        "list" => {
            for w in win::list() {
                println!("{}: {}{}", w.process(), w.title, if w.minimized { " (minimized)" } else { "" });
            }
            return Ok(());
        }
        "find" => {
            for (n, _) in find_app(name)?.iter().take(10) {
                println!("{n}");
            }
            return Ok(());
        }
        "open" => {
            let found = find_app(name)?;
            let Some((app, id)) = found.first() else { bail!("No installed app matches '{name}'.") };
            if Regex::new(r"(?i)uninstall|\bremove\b|reset|setup|installer")?.is_match(app) {
                confirm(&format!("Start '{app}'."), "apps", a.exact(2))?;
            }
            files::shell_open("explorer.exe", &format!(r"shell:AppsFolder\{id}"))?;
            println!("Opening {app}.");
            return Ok(());
        }
        _ => {}
    }
    let wins = find(name);
    let Some(w) = wins.first() else { bail!("No open window matches '{name}'.") };
    match action {
        "switch" => {
            if !win::focus(w.hwnd())? {
                bail!("Windows would not switch to {}.", w.title);
            }
            println!("Switched to {}.", w.title);
        }
        "minimize" => {
            wins.iter().for_each(|w| win::show(w.hwnd(), SW_MINIMIZE));
            println!("Minimized {} window(s).", wins.len());
        }
        "maximize" => {
            win::focus(w.hwnd())?;
            win::show(w.hwnd(), SW_MAXIMIZE);
            println!("Maximized {}.", w.title);
        }
        "restore" => {
            win::show(w.hwnd(), SW_RESTORE);
            println!("Restored {}.", w.title);
        }
        _ => {
            // polite close: apps with unsaved work show their own save prompt
            wins.iter().for_each(|w| win::close(w.hwnd()));
            sleep(Duration::from_millis(1200));
            let left = win::list().iter().filter(|x| wins.iter().any(|w| w.handle == x.handle)).count();
            if left > 0 {
                println!("Asked {name} to close, but {left} window(s) are still open, probably asking about unsaved work.");
            } else {
                println!("Closed {name}.");
            }
        }
    }
    Ok(())
}
