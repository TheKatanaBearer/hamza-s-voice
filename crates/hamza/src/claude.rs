//! One long-lived Claude Code process. Its output arrives in the shared inbox.
use crate::Event;
use anyhow::{Context, Result};
use common::{Config, NO_WINDOW, claude_exe, root, state};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::Sender;

pub const TOOLS: &str = "Bash,Read,Write,Edit,WebSearch,WebFetch";

/// What every run of Claude has in common: the instructions, and only the allowed tools.
pub fn command(model: &str) -> Command {
    let mut c = Command::new(claude_exe());
    c.current_dir(root()).creation_flags(NO_WINDOW).env("MSYS_NO_PATHCONV", "1");
    c.args(["-p", "--model", model, "--setting-sources", "project", "--settings", "claude-settings.json"]);
    c.args(["--strict-mcp-config", "--disable-slash-commands", "--permission-mode", "dontAsk", "--tools", TOOLS]);
    c.arg("--append-system-prompt-file").arg(root().join("prompt.md"));
    c
}

pub struct Claude {
    effort: String,
    inbox: Sender<Event>,
    process: Option<Child>,
    /// Which process this is; what an earlier one still says is ignored.
    pub id: u64,
    requests: u64,
    pub fresh: bool,
    pub model: String,
}

impl Claude {
    pub fn new(cfg: &Config, inbox: Sender<Event>) -> Claude {
        Claude {
            effort: cfg.effort.clone(),
            inbox,
            process: None,
            id: 0,
            requests: 0,
            fresh: true,
            model: cfg.model.clone(),
        }
    }

    /// Launch the process. It costs nothing until the first message is sent.
    pub fn start(&mut self) -> Result<()> {
        self.stop();
        let mut child = command(&self.model)
            .args(["--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
            .args(["--include-partial-messages", "--effort", &self.effort])
            .env("VOICE_SESSION", "1")
            .env_remove("VOICE_UNATTENDED")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Claude Code did not start")?;
        let out = child.stdout.take().context("no output from Claude Code")?;
        self.id += 1;
        let (id, inbox) = (self.id, self.inbox.clone());
        std::thread::spawn(move || read(out, id, inbox));
        self.process = Some(child);
        self.fresh = true;
        Ok(())
    }

    pub fn alive(&mut self) -> bool {
        self.process.as_mut().is_some_and(|p| matches!(p.try_wait(), Ok(None)))
    }

    fn write(&mut self, message: Value) -> Result<()> {
        let pipe = self.process.as_mut().and_then(|p| p.stdin.as_mut()).context("Claude Code is not running")?;
        writeln!(pipe, "{message}")?;
        Ok(pipe.flush()?)
    }
    fn request(&mut self, request: Value) -> Result<()> {
        self.requests += 1;
        let id = format!("hamza-{}", self.requests);
        self.write(json!({ "type": "control_request", "request_id": id, "request": request }))
    }

    pub fn send(&mut self, text: &str) -> Result<()> {
        if !self.alive() {
            self.start()?;
        }
        let text = if std::mem::take(&mut self.fresh) { preamble() + text } else { text.to_string() };
        self.write(json!({ "type": "user", "message": { "role": "user", "content": text } }))
    }
    pub fn interrupt(&mut self) -> Result<()> {
        self.request(json!({ "subtype": "interrupt" }))
    }
    /// Change model from the next message on; the conversation carries over.
    pub fn switch(&mut self, model: &str) -> Result<()> {
        self.model = model.into();
        if self.alive() { self.request(json!({ "subtype": "set_model", "model": model })) } else { Ok(()) }
    }
    pub fn stop(&mut self) {
        if let Some(mut p) = self.process.take() {
            let _ = p.kill();
            let _ = p.wait();
        }
    }
}
impl Drop for Claude {
    fn drop(&mut self) {
        self.stop();
    }
}

fn preamble() -> String {
    let notes = std::fs::read_to_string(state().join("notes.md")).unwrap_or_else(|_| "none yet".into());
    let time = chrono::Local::now().format("%A %d %B %Y %H:%M");
    format!("[Session start, {time}. Notes the user asked you to remember:\n{notes}]\n")
}

fn read(out: ChildStdout, id: u64, inbox: Sender<Event>) {
    for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
        let Ok(e) = serde_json::from_slice::<Value>(&line) else { continue };
        for event in events(&e, id) {
            if inbox.send(event).is_err() {
                return;
            }
        }
    }
    let _ = inbox.send(Event::Dead(id));
}

/// What one line of Claude Code's output means for the conversation.
fn events(e: &Value, id: u64) -> Vec<Event> {
    match e["type"].as_str() {
        Some("stream_event") => {
            let (inner, delta) = (&e["event"], &e["event"]["delta"]);
            if delta["type"] == "text_delta" {
                vec![Event::Text(delta["text"].as_str().unwrap_or("").into(), id)]
            } else if inner["type"] == "content_block_stop" {
                vec![Event::BlockEnd(id)]
            } else {
                vec![]
            }
        }
        Some("assistant") => {
            let parts = e["message"]["content"].as_array().into_iter().flatten();
            parts.filter(|p| p["type"] == "tool_use").map(|p| Event::Tool(p["input"].clone(), id)).collect()
        }
        Some("result") => vec![Event::Result(e.clone(), id)],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn output_lines() {
        let get = |s: &str| events(&serde_json::from_str(s).unwrap(), 3);
        let text = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}}}"#;
        assert!(matches!(&get(text)[..], [Event::Text(t, 3)] if t == "Hi"));
        let stop = r#"{"type":"stream_event","event":{"type":"content_block_stop"}}"#;
        assert!(matches!(&get(stop)[..], [Event::BlockEnd(3)]));
        let tool = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"x"},{"type":"tool_use","input":{"command":"a"}}]}}"#;
        assert!(matches!(&get(tool)[..], [Event::Tool(v, 3)] if v["command"] == "a"));
        assert!(matches!(&get(r#"{"type":"result","result":"done"}"#)[..], [Event::Result(_, 3)]));
        assert!(get(r#"{"type":"system"}"#).is_empty());
    }
}
