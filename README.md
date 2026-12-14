# Hamza

A voice assistant for Windows that you talk to like a person. It runs [Claude Code](https://claude.com/claude-code) in the background, so it can open apps, find and convert files, search the web, set reminders, look at your screen, and write and run C++. Risky steps, such as deleting a file or restarting, wait for your spoken "yes" ([how that works, and its limits](#confirmation)).

Written in Rust. Speech recognition, the voice and [control by hand](#control-by-hand) run on your own PC.

## Install
You need 64-bit Windows (made and tested on Windows 11) and:
- [Git for Windows](https://git-scm.com/download/win), which Claude Code also uses to run the helpers
- [Rust](https://rustup.rs)
- Visual Studio or its Build Tools, with the C++ tools
- [Claude Code](https://claude.com/claude-code), installed and signed in
- Word, Excel and PowerPoint, only for converting Office files

```
git clone https://github.com/TheKatanaBearer/hamza-s-voice.git
cd hamza-s-voice
cargo run --release -p setup
hamza.cmd
```

Setup builds everything into `bin/` and downloads the speech models, about 900 MB. To start Hamza whenever you sign in to Windows, run `hamza.cmd autostart on`.

## Using it
It waits in the background. Say "Hamza, you there?" or go straight to "Hamza, what's the weather?". After that just talk; 45 seconds of silence and it goes back to waiting.

- Talk over it whenever you like: it stops and listens. "Stop" makes it quiet. "Goodbye" ends the conversation, and it keeps waiting for its name.
- "Hamza, switch to Opus" changes the model on the spot and keeps the conversation; Haiku, Sonnet, Opus and Fable all work. "Switch to Opus and explain this error" does both, "switch model" asks which one, "which model are you using?" tells you, and "go back to the default model" returns to the one in `config.json`. The choice lasts until Hamza is closed. If a model does not work on your account, it goes back to the previous one.
- "Hamza, turn yourself off" closes it. `hamza.cmd` turns it on again.
- The orb in the corner of the screen shows what it is doing, and your words as it hears them: orange = asleep, waiting for its name; green = listening; blue = hearing you; purple = thinking; orange = working on something; yellow = waiting for your yes or no; turquoise = speaking; grey with a power sign = off. The green ring running out is the 45 seconds. Click the orb for a menu that turns Hamza off (microphone and camera closed, talking stopped) or on, when it listens at once without its name, and the camera on or off. It stays on top of other windows, and it is left out of screenshots. "Show orb" in the tray menu hides it.
- If you talk to it while it is asleep, the orb shows what it heard and reminds you to say its name.
- Tray icon by the clock: orange = waiting for its name, green = in conversation, grey = microphone off. Click it to switch the microphone off or on; right-click to quit.
- It listens with the laptop's microphone and answers in your Bluetooth earphones, or on the laptop's speakers when none are connected. It follows within a few seconds when you connect or disconnect them. Reminders do the same.
- The microphone closes by itself while the PC is locked, and on battery after 15 idle minutes so the PC can sleep.
- `hamza.cmd autostart off` stops it starting with Windows; `hamza.cmd autostart on` brings that back.
- The conversation is logged in `state/assistant.log`. Speech not meant for it is neither logged nor sent (a few words of it may show by the orb for a moment). The log also notes when it falls asleep, wakes up, and loses the microphone.
- `hamza.cmd voices` plays every voice and lets you pick one.
- `hamza.cmd --text` lets you type; `hamza.cmd --window` shows the conversation in a window.
- `cargo run --release -p setup` rebuilds it after a change. Turn Hamza off first.

Speech recognition and the voice both run on this PC; no audio leaves it. Your words (as text), files Claude reads and screenshots you ask for are sent to Claude.

## Control by hand
Click the orb and choose "Turn camera on", or say "Hamza, turn on the camera". Hold up an open hand, palm towards the camera:
- Your hand moves the cursor. Moving slowly is for aiming; a quick movement goes further.
- Close your right hand into a fist for a left click. It is held while your hand is closed, so a fist that moves drags. Two quick fists are a double click.
- Close your left hand into a fist for a right click. While both hands are up, the right one moves the cursor; the left one moves it when it is alone.
- Point with the index finger of your right hand, the other fingers closed, and move it up or down to scroll what is under the cursor. Up scrolls up, and a quick movement scrolls further. To scroll on, bend the finger, bring your hand back and point again. Open your hand to move the cursor and click again.
- The real mouse keeps working, and goes first.

The dot on the orb: white = the camera is on and looking for an open hand, green = following your hand or scrolling, yellow = it sees a fist, no dot = the camera is off. Except for scrolling, a hand does nothing until it has been open for a moment, so resting your chin on it does not click.

"Turn off the camera", the orb's menu or the tray menu switches it off. It also closes when you turn Hamza off and while the PC is locked. Pictures are looked at in memory on this PC: they are never saved, sent anywhere or shown to Claude. `bin\hamza.exe bench hands` shows what it sees for ten seconds without touching the mouse.

## Settings: `config.json`
| Key | Meaning |
|---|---|
| `model`, `effort` | `sonnet` and `low` answer fastest; `opus` is more capable and slower. This is the model it starts with, and the one scheduled automations use |
| `voice` | `F1` to `F5`, `M1` to `M5` |
| `speech_speed` | 1.0 is slower, 1.15 is brisk |
| `voice_quality` | 5; up to 8 sounds smoother but starts later |
| `listen_on` | `auto` = a Bluetooth headset for both while one is connected, otherwise the laptop; `laptop` = the PC's own microphone, with the sound in Bluetooth earphones when connected; `bluetooth` = only a Bluetooth headset, for both |
| `mic` | `null` = choose by `listen_on`, or part of a device name |
| `mic_sensitivity` | 0.5; lower (0.3) if quiet speech is missed, higher (0.7) if noise triggers it |
| `noise_suppression` | `true` = for noisy places: filters noise and ignores voices further away |
| `noise_margin` | 2.5 = how much louder than the room you must be; lower (2.0) if it misses you, higher (3.5) if other people set it off |
| `pause_seconds` | how long a pause means you have finished; raise it if you get cut off |
| `interruptible` | `false` = background noise cannot interrupt it |
| `wake_word` | `false` = never needs "Hamza" |
| `follow_up_seconds` | 45 = how long it keeps listening without its name after the last exchange |
| `orb` | where the orb sits: `bottom-right`, `bottom-left`, `bottom-center`, `top-right`, `top-left`, `top-center`, or `false` for none |
| `camera` | `null` = the first one that works, or part of a camera's name |
| `hand_speed` | 1.0; higher moves the cursor further for the same movement of your hand |

## Layout
- `crates/hamza`: the assistant, `bin/hamza.exe` (with a console) and `bin/hamzaw.exe` (without)
  - `voice.rs`: echo cancellation, turn-taking and recognition; `tts.rs`: the voice; `audio.rs`: chooses and opens the microphone and speakers
  - `assistant.rs`: the conversation, and the only code that can approve a risky action; `text.rs`: the phrases it understands itself
  - `claude.rs`: the Claude Code process; `jobs.rs`: reminders, automations, choosing a voice, starting with Windows
  - `eye.rs`: switching the camera and working the mouse; `camera.rs`: its pictures; `hands.rs`: finding hands in them; `pointer.rs`: what a hand means
  - `orb.rs`, `menu.rs`, `tray.rs`, `background.rs`: the orb and its menu, the tray icon, single copy, when the microphone may be open
  - `bench.rs`: tests without a person or any sound; `bin/hamza.exe bench` lists them
- `crates/tools`: `bin/tools.exe`, one helper per capability; run `bin/tools.exe NAME` for usage
- `crates/common`: settings and shared code; `crates/setup`: the build and download program
- `prompt.md`: instructions for Claude; `claude-settings.json`: the allowed tools list
- `state/`: notes, reminders, automations (not writable by Claude directly)
- `workspace/`: the only folder Claude may edit directly

`cargo test --release` runs the tests.

### The earlier version
Hamza was first written in Python and PowerShell. That version is still here until the Rust one has proved itself: `assistant.py`, `voice_io.py`, `headset.py`, `orb.py`, `background.py`, `speak.py`, `assistant-prompt.md`, `src/`, `tools/`, `setup.ps1`, `autostart.ps1`, `start.cmd`, `voices.cmd` and `.claude/settings.json`. Both use the same settings and notes, and only one can run at a time.

## Confirmation
A helper that detects a risky action only queues it. The assistant reads the exact action aloud, and runs it only after an answer that starts with "yes". Anything else, or 12 seconds of silence, cancels it. Scheduled automations can never confirm, so risky steps are refused there.

Limits: keyboard and mouse actions are judged by window, control name and key, so an unlabelled button or an unusual web page can slip past the automatic check; there Claude's instructions are the only guard. The C++ check is a word list, not a sandbox. Windows running as administrator cannot be controlled.

Reminders and automations are in Task Scheduler under `ClaudeVoice`.
