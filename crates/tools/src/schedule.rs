//! Recurring automations, each an unattended run of Claude.
//! <when>: daily, weekdays, weekends, or days such as "Monday,Thursday"
use crate::{Args, gate::confirm, tasks};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local, NaiveTime};
use common::{state, workspace};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize)]
struct Automation {
    id: String,
    name: String,
    when: String,
    time: String,
    prompt: String,
}

const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/// "Tech news!" -> "tech-news", used for the file and the task.
fn slug(name: &str) -> String {
    let plain: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' }).collect();
    plain.split_whitespace().collect::<Vec<_>>().join("-")
}
fn days(when: &str) -> Result<Vec<&'static str>> {
    match when.trim().to_lowercase().as_str() {
        "daily" => Ok(vec![]),
        "weekdays" => Ok(DAYS[..5].to_vec()),
        "weekends" => Ok(DAYS[5..].to_vec()),
        list => list
            .split(',')
            .map(|d| DAYS.into_iter().find(|x| x.eq_ignore_ascii_case(d.trim())).with_context(|| format!("'{d}' is not a day.")))
            .collect(),
    }
}
fn trigger(when: &str, time: NaiveTime) -> Result<String> {
    let days = days(when)?;
    let start = Local::now().date_naive().and_time(time).format("%Y-%m-%dT%H:%M:%S");
    let schedule = if days.is_empty() {
        "<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>".to_string()
    } else {
        let days: String = days.iter().map(|d| format!("<{d} />")).collect();
        format!("<ScheduleByWeek><DaysOfWeek>{days}</DaysOfWeek><WeeksInterval>1</WeeksInterval></ScheduleByWeek>")
    };
    Ok(format!("<CalendarTrigger><StartBoundary>{start}</StartBoundary><Enabled>true</Enabled>{schedule}</CalendarTrigger>"))
}
fn read(f: PathBuf) -> Option<Automation> {
    serde_json::from_str(std::fs::read_to_string(f).ok()?.trim_start_matches('\u{feff}')).ok()
}

pub fn run(a: &Args) -> Result<()> {
    let dir = state().join("automations");
    std::fs::create_dir_all(&dir)?;
    let (action, name) = (a.action(), a.at(1));
    let id = slug(name);
    let (file, task) = (dir.join(format!("{id}.json")), format!("Auto-{id}"));
    if matches!(action, "create" | "last" | "run" | "remove") && (id.is_empty() || (action != "create" && !file.exists())) {
        bail!("No automation called '{name}'. Use: list.");
    }
    match action {
        "create" => {
            let (when, time, prompt) = (a.at(2), a.at(3), a.at(4));
            if prompt.is_empty() {
                bail!("usage: create <name> <daily|weekdays|weekends|Monday,...> <HH:mm> <prompt>");
            }
            let at = NaiveTime::parse_from_str(time, "%H:%M").with_context(|| format!("'{time}' is not a time. Use HH:mm."))?;
            let trigger = trigger(when, at)?;
            if file.exists() {
                let what = format!("Replace the existing automation '{name}' with: {when} at {time}, {prompt}");
                confirm(&what, "schedule", a.exact(5))?;
            }
            tasks::register(&task, &trigger, "automation", &id, false)?;
            let x = Automation { id, name: name.into(), when: when.into(), time: time.into(), prompt: prompt.into() };
            std::fs::write(&file, serde_json::to_string_pretty(&x)?)?;
            println!("Automation '{name}' will run {when} at {time}: {prompt}");
        }
        "list" => {
            let all: Vec<_> = std::fs::read_dir(&dir)?.flatten().filter_map(|e| read(e.path())).collect();
            if all.is_empty() {
                println!("No automations.");
            }
            for x in all {
                println!("{}: {} at {}. {}", x.name, x.when, x.time, x.prompt);
            }
        }
        "last" => {
            let start = format!("{id} ");
            let newest = std::fs::read_dir(workspace().join("automations"))
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(&start))
                .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
                .max();
            match newest {
                Some((t, p)) => {
                    let t = DateTime::<Local>::from(t).format("%Y-%m-%d %H:%M");
                    println!("Run at {t}:\n{}", std::fs::read_to_string(p)?);
                }
                None => println!("It has not run yet."),
            }
        }
        "run" => {
            tasks::start(&task)?;
            println!("Started '{name}'. It will speak when it is finished.");
        }
        "remove" => {
            confirm(&format!("Delete the automation '{name}'."), "schedule", a.exact(2))?;
            tasks::unregister(&task)?;
            std::fs::remove_file(file)?;
            println!("Deleted the automation '{name}'.");
        }
        _ => println!(
            "usage: create <name> <daily|weekdays|weekends|Monday,...> <HH:mm> <prompt> | list | last <name> | run <name> | remove <name>"
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_and_days() {
        assert_eq!(slug("Tech  news!"), "tech-news");
        assert_eq!(slug("../x"), "x");
        assert_eq!(days("monday, Friday").unwrap(), ["Monday", "Friday"]);
        assert_eq!(days("weekends").unwrap(), ["Saturday", "Sunday"]);
        assert!(days("someday").is_err());
        assert!(trigger("daily", NaiveTime::MIN).unwrap().contains("ScheduleByDay"));
    }
}
