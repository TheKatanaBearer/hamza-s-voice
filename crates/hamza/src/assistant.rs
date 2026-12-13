//! The conversation. Claude's words are spoken sentence by sentence while it is still writing, and the user can
//! interrupt at any time. This is also the only code that can approve a risky action.
use crate::claude::Claude;
use crate::eye::Eye;
use crate::orb::{State, View};
use crate::text::*;
use crate::voice::{Room, Voice};
use crate::{Event, now, print};
use anyhow::Result;
use common::{Config, NO_WINDOW, Pending, action_hash, approved, cut, pending, root};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the orb, the tray icon and the microphone need to know about the conversation.
pub struct Status {
    cfg: Config,
    text_mode: bool,
    background: bool,
    pub voice: Option<Arc<Voice>>,
    pub eye: Arc<Eye>,
    inbox: Sender<Event>,
    now: Mutex<Now>,
}
#[derive(Default)]
struct Now {
    awake_until: f64,
    doing: Option<State>,
    last_heard: f64,
    /// Words, and when they were said.
    heard: (String, f64),
    missed: (String, f64),
}

impl Status {
    fn always_on(&self) -> bool {
        self.text_mode || !(self.cfg.wake_word || self.background)
    }
    pub fn awake_until(&self) -> f64 {
        self.now.lock().unwrap().awake_until
    }
    pub fn last_heard(&self) -> f64 {
        self.now.lock().unwrap().last_heard
    }
    pub fn doing(&self) -> Option<State> {
        self.now.lock().unwrap().doing
    }
    fn set_doing(&self, s: Option<State>) {
        self.now.lock().unwrap().doing = s;
    }
    fn stay_awake(&self) {
        self.now.lock().unwrap().awake_until = now() + self.cfg.follow_up_seconds;
    }

    /// The user clicked the orb or the tray icon. On = listening at once, without the name.
    pub fn switched(&self, on: bool) {
        self.now.lock().unwrap().awake_until = if on { now() + self.cfg.follow_up_seconds } else { 0.0 };
        if !on {
            if let Some(v) = &self.voice {
                v.hush();
            }
            if self.doing().is_some() {
                // also drop what it was working on or asking about
                let _ = self.inbox.send(Event::Said("stop".into(), now()));
            }
        }
    }

    /// Are these words, still being spoken, meant for Hamza? The first moments are needed to find out.
    fn for_us(&self, started: f64, text: &str, seconds: f64) -> bool {
        let awake = {
            let n = self.now.lock().unwrap();
            n.doing.is_some() || started < n.awake_until
        };
        awake || self.always_on() || seconds < 2.5 || called(text)
    }

    /// What is going on right now.
    pub fn view(&self) -> View {
        let Some(v) = &self.voice else { return View::default() };
        if !v.active() {
            return View::default();
        }
        let (time, partial) = (now(), v.partial());
        let n = self.now.lock().unwrap();
        let awake = self.always_on() || n.doing.is_some() || time < n.awake_until;
        let view = |state, text: &str, left, level| View { state, text: text.into(), left, level, ..Default::default() };
        if v.user_talking() && (awake || v.started.get() < n.awake_until || called(&partial)) {
            return view(State::Hearing, &partial, 0.0, v.mic_level.get());
        }
        let recent = if time - n.heard.1 < 6.0 || n.doing.is_some() { n.heard.0.as_str() } else { "" };
        if v.speaking() && !v.paused() {
            return view(State::Speaking, recent, 0.0, v.voice_level.get());
        }
        if let Some(doing) = n.doing {
            return view(doing, recent, 0.0, 0.0);
        }
        if awake {
            if time - v.too_faint.get() < 3.0 {
                return view(State::Faint, "", 0.0, 0.0);
            }
            let left = if self.always_on() { 1.0 } else { (n.awake_until - time) / self.cfg.follow_up_seconds };
            return view(State::Listening, recent, left, 0.0);
        }
        if time - n.missed.1 < 4.0 {
            return view(State::Missed, &n.missed.0, 0.0, 0.0);
        }
        view(State::Asleep, "", 0.0, 0.0)
    }
}

/// How Hamza is running.
#[derive(Default)]
pub struct Mode {
    pub text: bool,
    pub background: bool,
    /// Say hello at once, when started by hand.
    pub hello: bool,
    pub simulated: Option<Room>,
}

pub struct Assistant {
    cfg: Config,
    mode: Mode,
    pub status: Arc<Status>,
    inbox: Receiver<Event>,
    claude: Claude,
    /// What happened since Claude's last reply, to be told with the next message.
    report: Vec<String>,
    /// The model to return to if the one just chosen turns out not to work.
    came_from: Option<String>,
    /// Just asked "which model?"
    choosing: bool,
}

fn is_waiting() -> bool {
    std::fs::read_dir(pending()).is_ok_and(|mut d| d.next().is_some())
}
fn clear(folder: &Path) {
    let _ = std::fs::create_dir_all(folder);
    for f in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let _ = std::fs::remove_file(f.path());
    }
}
fn pick(any: &[&'static str]) -> &'static str {
    any[fastrand::usize(..any.len())]
}

/// Claude's answer on its way to being spoken.
#[derive(Default)]
struct Answer {
    text: String,
    spoke: bool,
}

impl Assistant {
    pub fn new(cfg: Config, mut mode: Mode) -> Result<Assistant> {
        let (send, inbox) = channel();
        clear(&pending());
        clear(&approved());
        let voice = if mode.text {
            None
        } else {
            print("Waking up...");
            Some(Voice::new(&cfg, send.clone(), mode.simulated.take())?)
        };
        let status = Arc::new(Status {
            cfg: cfg.clone(),
            text_mode: mode.text,
            background: mode.background,
            voice,
            eye: Default::default(),
            inbox: send.clone(),
            now: Mutex::new(Now { last_heard: now(), ..Default::default() }),
        });
        if let Some(v) = &status.voice {
            let s = Arc::downgrade(&status);
            let show = move |started, text: &str, seconds| s.upgrade().is_some_and(|s| s.for_us(started, text, seconds));
            let _ = v.show_live.set(Box::new(show));
        }
        let claude = Claude::new(&cfg, send);
        Ok(Assistant { cfg, mode, status, inbox, claude, report: vec![], came_from: None, choosing: false })
    }

    // ---- the voice, if there is one ----
    fn speaking(&self) -> bool {
        self.status.voice.as_ref().is_some_and(|v| v.speaking())
    }
    fn hush(&self) {
        if let Some(v) = &self.status.voice {
            v.hush();
        }
    }
    fn resume(&self) {
        if let Some(v) = &self.status.voice {
            v.resume();
        }
    }
    fn say(&self, text: &str) {
        // a bare full stop means Claude chose to say nothing
        if has_words(text) {
            print(&format!("{NAME}: {}", text.trim()));
            self.say_quietly(text);
        }
    }
    /// Without a line in the log.
    fn say_quietly(&self, text: &str) {
        if let Some(v) = &self.status.voice {
            v.say(text);
        }
    }
    fn you(&self, text: &str) {
        self.status.now.lock().unwrap().heard = (text.into(), now());
        print(&format!("You: {text}"));
    }

    // ---- hearing ----
    fn next_event(&self, seconds: f64) -> Option<Event> {
        match self.inbox.recv_timeout(Duration::from_secs_f64(seconds)) {
            Ok(e) => Some(e),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => unreachable!("the assistant holds a sender itself"),
        }
    }
    /// Next thing the user says, as (text, time they began), or None if they are quiet for this long.
    fn hear(&self, seconds: f64) -> Option<(String, f64)> {
        if self.mode.text {
            return Some((type_in(), now()));
        }
        let end = now() + seconds;
        loop {
            match self.next_event(0.2) {
                Some(Event::Said(text, began)) => return Some((text, began)),
                Some(_) => {}
                None if now() > end && !self.status.voice.as_ref().is_some_and(|v| v.user_talking()) => return None,
                None => {}
            }
        }
    }
    /// Let the voice finish. If the user talks over it, stop and return what they said.
    fn wait_quiet(&self) -> Option<String> {
        while self.speaking() {
            if let Some(Event::Said(text, _)) = self.next_event(0.05) {
                self.hush();
                self.you(&text);
                return Some(text);
            }
        }
        None
    }

    // ---- one exchange ----
    fn speak_ready(&self, a: &mut Answer, everything: bool) {
        if is_waiting() {
            a.text.clear(); // the confirmation question comes next; nothing Claude adds may blur it
            return;
        }
        while let Some(end) = sentence_end(&a.text) {
            let rest = a.text.split_off(end);
            self.say(&std::mem::replace(&mut a.text, rest));
            a.spoke = true;
        }
        if !a.spoke && a.text.chars().count() > 45 {
            if let Some(end) = clause_end(&a.text) {
                let rest = a.text.split_off(end); // long opening sentence: start on its first clause
                self.say(&std::mem::replace(&mut a.text, rest));
                a.spoke = true;
            }
        }
        if everything && !a.text.trim().is_empty() {
            self.say(&std::mem::take(&mut a.text));
            a.spoke = true;
        }
    }

    fn turn(&mut self, text: &str) -> Result<Option<String>> {
        self.status.set_doing(Some(State::Thinking));
        let next = self.exchange(text);
        self.status.set_doing(None);
        next
    }
    /// Send text to Claude and speak the answer as it arrives. Returns the next thing said if interrupted.
    fn exchange(&mut self, text: &str) -> Result<Option<String>> {
        let news: String = self.report.drain(..).map(|r| format!("[Since your last reply: {r}]\n")).collect();
        self.claude.send(&(news + text))?;
        let (id, began) = (self.claude.id, now());
        let (mut answer, mut nudges, mut last, mut acted) = (Answer::default(), 0, now(), false);
        let mut stopped_for: Option<String> = None;
        loop {
            let Some(event) = self.next_event(0.5) else {
                let sound = self.status.voice.as_ref().map_or(0.0, |v| v.last_sound.get());
                if now() - began > 300.0 || (stopped_for.is_some() && now() - last > 6.0) {
                    self.claude.stop(); // stuck: the next request starts a fresh session
                    clear(&pending());
                    if stopped_for.is_none() {
                        self.say("That's taking far too long, so I stopped it.");
                    }
                    return Ok(stopped_for);
                }
                let quiet = now() - last.max(sound);
                if quiet > (7 + nudges * 8) as f64 && !self.speaking() && stopped_for.is_none() {
                    self.say(if nudges % 2 == 0 { "Still on it." } else { "Almost there." });
                    (nudges, last) = (nudges + 1, now());
                }
                continue;
            };
            let from = match &event {
                Event::Said(..) => id,
                Event::Text(_, n) | Event::BlockEnd(n) | Event::Tool(_, n) | Event::Result(_, n) | Event::Dead(n) => *n,
            };
            if from != id {
                continue; // left over from an earlier process
            }
            match event {
                Event::Said(said, _) => {
                    if is_yes(&said) && is_waiting() {
                        self.resume();
                        continue; // an early yes: the question has not been asked yet, so it does not count
                    }
                    self.hush();
                    self.you(&said);
                    last = now();
                    stopped_for = Some(match stopped_for {
                        Some(before) => format!("{before} {said}"),
                        None => {
                            self.claude.interrupt()?;
                            said
                        }
                    });
                }
                Event::Dead(_) => {
                    self.claude.stop();
                    if stopped_for.is_none() {
                        self.say("Sorry, I lost my train of thought. Could you say that again?");
                    }
                    return Ok(stopped_for);
                }
                Event::Result(_, _) if stopped_for.is_some() => {
                    clear(&pending());
                    let what = "The user interrupted you; they did not hear the rest, and anything queued was dropped";
                    self.report.push(what.into());
                    return Ok(stopped_for);
                }
                Event::Result(r, _) => {
                    let said = r["result"].as_str().unwrap_or("");
                    let back = self.came_from.take();
                    if let Some(back) = back.filter(|_| r["is_error"] == true) {
                        // for example a model this account cannot use
                        print(&format!("   ({} failed: {})", self.claude.model, cut(said, 200)));
                        let (bad, good) = (spoken_model(&self.claude.model), spoken_model(&back));
                        self.say(&format!("{bad} isn't working for me right now, so I'm back on {good}."));
                        self.claude.switch(&back)?;
                        clear(&pending());
                        // ask again, unless part of it was already done
                        return Ok((!answer.spoke && !acted).then(|| text.to_string()));
                    }
                    self.speak_ready(&mut answer, true);
                    for d in r["permission_denials"].as_array().into_iter().flatten() {
                        print(&format!("   (blocked: {})", cut(&d["tool_input"].to_string(), 200)));
                    }
                    if !answer.spoke && !is_waiting() {
                        self.say(if said.is_empty() { "Sorry, something went wrong there." } else { said });
                    }
                    return Ok(None);
                }
                _ if stopped_for.is_some() => {}
                Event::Text(t, _) => {
                    last = now();
                    self.status.set_doing(Some(State::Thinking));
                    answer.text.push_str(&t);
                    self.speak_ready(&mut answer, false);
                }
                Event::BlockEnd(_) => {
                    last = now();
                    self.speak_ready(&mut answer, true);
                }
                Event::Tool(input, _) => {
                    (last, acted) = (now(), true);
                    self.status.set_doing(Some(State::Working));
                    print(&format!("   > {}", cut(&input.to_string(), 200)));
                }
            }
        }
    }

    // ---- confirmation ----
    /// Only a clear yes that began after the question was fully spoken counts.
    fn ask_yes(&self, description: &str) -> bool {
        self.say(description);
        self.say("Should I go ahead?");
        for attempt in 0..2 {
            // talking over the question can only refuse it; otherwise it is asked to the end
            while self.speaking() {
                if let Some(Event::Said(early, _)) = self.next_event(0.05) {
                    print(&format!("   (during the question: {early})"));
                    if is_no(&early) {
                        return false;
                    }
                    self.resume();
                }
            }
            let asked = now();
            let answer = loop {
                let Some((answer, began)) = self.hear(12.0) else { return false };
                print(&format!("   (answer: {answer})"));
                if is_no(&answer) {
                    return false;
                }
                if began >= asked - 0.1 {
                    break answer;
                }
            };
            if is_yes(&answer) {
                return true;
            }
            if attempt == 0 {
                self.say("I just need a yes or a no.");
            }
        }
        false
    }

    /// Ask about each queued action. Only this method can approve one.
    fn confirm_pending(&mut self) -> Result<()> {
        let done = self.confirm_each();
        self.status.set_doing(None);
        done
    }
    fn confirm_each(&mut self) -> Result<()> {
        let mut files: Vec<_> = std::fs::read_dir(pending())?.flatten().map(|e| e.path()).collect();
        files.sort();
        for f in files {
            let text = std::fs::read_to_string(&f)?;
            std::fs::remove_file(&f)?;
            let item: Pending = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
            self.status.set_doing(Some(State::Asking));
            if !self.ask_yes(&item.description) {
                self.hush();
                self.say("No problem, I'll leave it.");
                self.report.push(format!("NOT done, the user did not say yes: {}", item.description));
                continue;
            }
            self.status.set_doing(Some(State::Working));
            self.say_quietly("Okay.");
            let pass = approved().join(action_hash(&item.tool, &item.args));
            std::fs::write(&pass, "")?;
            let (out, ok) = run_tool(&item.tool, &item.args);
            let _ = std::fs::remove_file(&pass);
            print(&format!("   ({})", cut(&out, 500)));
            if !ok {
                self.say(&format!("That didn't work. {}", cut(&out.replace("ERROR: ", ""), 200)));
            } else if matches!(item.tool.as_str(), "system" | "code") && out.chars().count() < 250 {
                self.say(&out);
            } else {
                self.say(pick(&["Done.", "All done."]));
            }
            self.report.push(format!("The user said yes to: {} Result: {}", item.description, cut(&out, 4000)));
        }
        Ok(())
    }

    // ---- choosing the model ----
    /// Handle "switch to Opus" and the like. Returns whether it was that, and anything else that was asked for.
    fn model_command(&mut self, text: &str) -> Result<(bool, Option<String>)> {
        let choosing = std::mem::take(&mut self.choosing);
        let (model, rest) = match model_command(text, choosing) {
            None => return Ok((false, None)),
            Some(ModelCommand::Which) => {
                self.say(&format!("I'm on {}.", spoken_model(&self.claude.model)));
                return Ok((true, None));
            }
            Some(ModelCommand::Ask) => {
                self.choosing = true;
                self.say("Sure, which one? Haiku, Sonnet, Opus or Fable?");
                return Ok((true, None));
            }
            Some(ModelCommand::Switch(m, rest)) => (m.map_or(self.cfg.model.clone(), String::from), rest),
        };
        let name = spoken_model(&model);
        if name == spoken_model(&self.claude.model) {
            self.say(&format!("I'm already on {name}."));
        } else {
            let origin = self.came_from.take().unwrap_or_else(|| self.claude.model.clone());
            self.came_from = (spoken_model(&origin) != name).then_some(origin); // None: back where we started
            self.claude.switch(&model)?;
            print(&format!("   (model: {model})"));
            self.say(&format!("Okay, I'm on {name} now."));
        }
        Ok((true, rest))
    }

    // ---- the camera ----
    fn camera(&self, on: bool) {
        let eye = &self.status.eye;
        self.say(match (on, eye.is_on()) {
            _ if !eye.is_ready() => "The camera only works when you're talking to me, not typing.",
            (true, true) => "It's already on. Show me an open hand.",
            (true, false) => "Okay, camera's coming on. Show me an open hand.",
            (false, true) => "Okay, camera's off.",
            (false, false) => "It's already off.",
        });
        eye.switch(on && eye.is_ready());
    }

    // ---- the conversation ----
    /// Back to waiting for the name, with a fresh session ready so the next answer is quick.
    fn rest(&mut self) {
        self.status.now.lock().unwrap().awake_until = 0.0;
        if let Err(e) = self.claude.start() {
            print(&format!("   ({e:#})"));
        }
    }

    /// Wait for something that is meant for Hamza.
    fn next_request(&mut self) -> String {
        loop {
            let Some((mut text, began)) = self.hear(if self.mode.background { 600.0 } else { f64::INFINITY }) else {
                // quiet for ten minutes: forget the old conversation
                if !self.claude.fresh || !self.claude.alive() {
                    self.rest();
                }
                continue;
            };
            let awake = self.status.always_on() || began < self.status.awake_until();
            if !awake && !called(&text) {
                if let Some(late) = called_late(&text) {
                    text = late.to_string();
                }
            }
            if awake || called(&text) {
                self.hush(); // if this interrupted something, the voice is still paused and would stay silent
                if !self.mode.text {
                    self.you(&text);
                }
                return text;
            }
            // Not for us: never stored or sent. A short one shows by the orb for a moment, in case
            // it was the name, misheard.
            if text.split_whitespace().count() <= 8 {
                self.status.now.lock().unwrap().missed = (text, now());
            }
            self.resume();
        }
    }

    pub fn run(&mut self) -> Result<()> {
        let mut text: Option<String> = None;
        if self.mode.background {
            if let Err(e) = self.claude.start() {
                print(&format!("   ({e:#})"));
            }
            if self.mode.hello {
                self.say("Yeah, I'm here.");
                self.status.stay_awake();
            }
        } else {
            let hello = "[The user just opened the app. Greet them in one short, natural sentence, with no tools. \
                         Use their name only if your notes have it.]";
            text = self.turn(hello)?.or_else(|| self.wait_quiet());
            self.status.stay_awake();
        }
        loop {
            let mut request = match text.take() {
                Some(t) => t,
                None => self.next_request(),
            };
            self.status.now.lock().unwrap().last_heard = now();
            self.status.stay_awake();
            if called(&request) {
                request = without_name(&request);
            }
            if self.mode.text && request == "\u{4}" {
                break; // the end of what was typed
            } else if request.is_empty() || is_there(&request) {
                let hello: &[&str] =
                    if request.is_empty() { &["Yeah?", "I'm here."] } else { &["Yeah, I'm here.", "Hey, what's up?", "I'm here."] };
                self.say(pick(hello));
                text = self.wait_quiet();
                continue;
            } else if is_off(&request) {
                self.say("Okay, turning myself off.");
                self.wait_quiet();
                break;
            } else if is_bye(&request) {
                self.say("Bye for now.");
                text = self.wait_quiet();
                if !self.mode.background {
                    break;
                }
                self.rest();
                continue;
            } else if is_enough(&request) {
                continue;
            } else if let Some(on) = camera_command(&request) {
                self.camera(on);
                text = self.wait_quiet();
                self.status.stay_awake();
                continue;
            }
            text = self.answer(&request).unwrap_or_else(|e| {
                print(&format!("   (error: {e:#})"));
                self.claude.stop();
                clear(&pending());
                self.say("Sorry, something went wrong there. Try me again?");
                None
            });
            self.status.now.lock().unwrap().last_heard = now();
            self.status.stay_awake();
        }
        self.claude.stop();
        if let Some(v) = &self.status.voice {
            v.shut();
        }
        Ok(())
    }
    fn answer(&mut self, request: &str) -> Result<Option<String>> {
        let (handled, rest) = self.model_command(request)?;
        let mut next = rest;
        if !handled {
            next = self.turn(request)?;
            if next.is_none() && is_waiting() {
                self.confirm_pending()?;
            }
        }
        Ok(next.or_else(|| self.wait_quiet()))
    }
}

/// A typed line, or Ctrl+D at the end of the input.
fn type_in() -> String {
    print!("You: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().read_line(&mut line) {
        Ok(n) if n > 0 => line.trim().to_string(),
        _ => "\u{4}".into(),
    }
}

/// Run an approved action: what it printed, and whether it worked.
fn run_tool(tool: &str, args: &[String]) -> (String, bool) {
    let started = Command::new(root().join(r"bin\tools.exe"))
        .arg(tool)
        .args(args)
        .current_dir(root())
        .env("VOICE_SESSION", "1")
        .env_remove("VOICE_UNATTENDED")
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn();
    let mut child = match started {
        Ok(c) => c,
        Err(e) => return (format!("ERROR: {e}"), false),
    };
    let mut pipe = child.stdout.take().unwrap();
    let (tell, text) = channel();
    std::thread::spawn(move || {
        let mut out = vec![];
        let _ = pipe.read_to_end(&mut out);
        let _ = tell.send(String::from_utf8_lossy(&out).trim().to_string());
    });
    let end = now() + 180.0;
    loop {
        match child.try_wait() {
            // a program it started may hold the pipe open, so do not wait for that for ever
            Ok(Some(s)) => return (text.recv_timeout(Duration::from_secs(2)).unwrap_or_default(), s.success()),
            Ok(None) if now() < end => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                return ("it took too long.".into(), false);
            }
        }
    }
}
