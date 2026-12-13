//! Reminders and timers.
use crate::{Args, tasks};
use anyhow::{Context, Result, bail};
use chrono::{Days, Local, NaiveDateTime, NaiveTime, TimeDelta};
use common::state;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug)]
struct Reminder {
    id: String,
    when: String,
    text: String,
}

fn all() -> Vec<Reminder> {
    let files = std::fs::read_dir(state().join("reminders")).into_iter().flatten().flatten();
    let mut r: Vec<Reminder> = files
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str(std::fs::read_to_string(e.path()).ok()?.trim_start_matches('\u{feff}')).ok())
        .collect();
    r.sort_by(|a, b| a.when.cmp(&b.when));
    r
}

/// "2026-12-24 18:30", with or without seconds, or only a time, which means today.
fn parse(when: &str, now: NaiveDateTime) -> Result<NaiveDateTime> {
    let when = when.trim().replace('T', " ");
    for f in ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(&when, f) {
            return Ok(t);
        }
    }
    let time = NaiveTime::parse_from_str(&when, "%H:%M").with_context(|| format!("'{when}' is not a time. Use yyyy-MM-dd HH:mm."))?;
    Ok(now.date().and_time(time))
}

pub fn run(a: &Args) -> Result<()> {
    let dir = state().join("reminders");
    std::fs::create_dir_all(&dir)?;
    let when = a.at(1);
    match a.action() {
        action @ ("in" | "at") => {
            let text = a.at(2);
            if text.is_empty() {
                bail!("What should the reminder say?");
            }
            let now = Local::now().naive_local();
            let at = if action == "in" {
                let minutes: f64 = when.parse().with_context(|| format!("'{when}' is not a number of minutes."))?;
                let ms = TimeDelta::try_milliseconds((minutes * 60000.0) as i64).context("That is too far away.")?;
                now.checked_add_signed(ms).context("That is too far away.")?
            } else {
                parse(when, now)?
            };
            if at <= now {
                bail!("That time has already passed: {}", at.format("%Y-%m-%d %H:%M"));
            }
            let id = format!("{:08x}", fastrand::u32(..));
            let iso = |t: NaiveDateTime| t.format("%Y-%m-%dT%H:%M:%S").to_string();
            let file = dir.join(format!("{id}.json"));
            let r = Reminder { id: id.clone(), when: iso(at), text: text.into() };
            std::fs::write(&file, serde_json::to_string_pretty(&r)?)?;
            let end = at.checked_add_days(Days::new(1)).context("That is too far away.")?;
            let trigger = format!(
                "<TimeTrigger><StartBoundary>{}</StartBoundary><EndBoundary>{}</EndBoundary><Enabled>true</Enabled></TimeTrigger>",
                iso(at),
                iso(end)
            );
            if let Err(e) = tasks::register(&format!("Reminder-{id}"), &trigger, "notify", &id, true) {
                let _ = std::fs::remove_file(file);
                return Err(e);
            }
            println!("Reminder set for {}: {text}", at.format("%A %-d %B, %H:%M:%S"));
        }
        "list" => {
            let r = all();
            if r.is_empty() {
                println!("No reminders.");
            }
            for r in r {
                println!("{}  {}  {}", r.id, r.when, r.text);
            }
        }
        "cancel" => {
            let wanted = when.to_lowercase();
            let m: Vec<_> = all()
                .into_iter()
                .filter(|r| !wanted.is_empty() && (r.id == wanted || r.text.to_lowercase().contains(&wanted)))
                .collect();
            let [r] = m.as_slice() else { bail!("{} reminders match. Use: list, then cancel <id>.", m.len()) };
            let _ = tasks::unregister(&format!("Reminder-{}", r.id));
            std::fs::remove_file(dir.join(format!("{}.json", r.id)))?;
            println!("Cancelled: {}", r.text);
        }
        _ => println!("usage: in <minutes> <text> | at \"<yyyy-MM-dd HH:mm>\" <text> | list | cancel <id|words>"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn times() {
        let now = NaiveDateTime::parse_from_str("2026-12-13 10:00", "%Y-%m-%d %H:%M").unwrap();
        for (given, want) in [
            ("2026-12-24 18:30", "2026-12-24 18:30:00"),
            ("2026-12-24T18:30:15", "2026-12-24 18:30:15"),
            ("21:05", "2026-12-13 21:05:00"),
        ] {
            assert_eq!(parse(given, now).unwrap().to_string(), want);
        }
        assert!(parse("tomorrow", now).is_err());
    }
}
