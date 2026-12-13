//! Long-term notes, loaded into every session.
use crate::{Args, gate::confirm};
use anyhow::{Result, bail};
use common::state;
use std::io::Write;

pub fn run(a: &Args) -> Result<()> {
    let f = state().join("notes.md");
    let all = std::fs::read_to_string(&f).unwrap_or_default();
    let lines: Vec<&str> = all.lines().filter(|l| !l.is_empty()).collect();
    match a.action() {
        "add" => {
            let t = a.at(1).split_whitespace().collect::<Vec<_>>().join(" ");
            if t.is_empty() {
                bail!("Nothing to remember.");
            }
            let mut out = std::fs::OpenOptions::new().create(true).append(true).open(&f)?;
            write!(out, "- {t} ({})\r\n", chrono::Local::now().format("%Y-%m-%d"))?;
            println!("Remembered: {t}");
        }
        "list" if lines.is_empty() => println!("No notes yet."),
        "list" => println!("{}", lines.join("\n")),
        "forget" => {
            let wanted = a.at(1).to_lowercase();
            let (gone, kept): (Vec<&str>, Vec<&str>) =
                lines.iter().partition(|l| !wanted.is_empty() && l.to_lowercase().contains(&wanted));
            if gone.is_empty() {
                bail!("No note contains '{}'.", a.at(1));
            }
            confirm(&format!("Forget {} note(s): {}", gone.len(), gone.join(" ")), "memory", a.exact(2))?;
            std::fs::write(&f, kept.iter().map(|l| format!("{l}\r\n")).collect::<String>())?;
            println!("Forgot {} note(s).", gone.len());
        }
        _ => println!("usage: add <fact> | list | forget <words>"),
    }
    Ok(())
}
