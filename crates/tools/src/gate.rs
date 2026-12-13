//! The confirmation gate.
use anyhow::Result;
use common::{Pending, action_hash, approved, pending};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Returns only if the user has just said "yes" to this exact command. Otherwise it queues the command and exits.
///
/// Hamza reads the queue, asks aloud, and after a spoken yes writes state\approved\<hash> and runs the command itself.
/// Claude cannot write to state\, so it cannot approve its own requests.
pub fn confirm(description: &str, tool: &str, args: Vec<String>) -> Result<()> {
    let hash = action_hash(tool, &args);
    let ok = approved().join(&hash);
    if let Ok(m) = ok.metadata() {
        let fresh = m.modified()?.elapsed().unwrap_or_default() < Duration::from_secs(60);
        std::fs::remove_file(&ok)?;
        if fresh {
            return Ok(());
        }
    }
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if set("VOICE_UNATTENDED") {
        println!("REFUSED: this needs a spoken yes and nobody is present. Not done: {description}");
        std::process::exit(3);
    }
    if !set("VOICE_SESSION") {
        println!(
            "REFUSED: this needs a spoken yes, which only works inside the voice assistant (start.cmd). Not done: {description}"
        );
        std::process::exit(3);
    }
    std::fs::create_dir_all(pending())?;
    let item = Pending { description: description.into(), tool: tool.into(), args, hash };
    let order = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    std::fs::write(pending().join(format!("{order:020}.json")), serde_json::to_string_pretty(&item)?)?;
    println!("QUEUED, NOT DONE YET. The assistant will now ask the user aloud: {description}");
    std::process::exit(0);
}
