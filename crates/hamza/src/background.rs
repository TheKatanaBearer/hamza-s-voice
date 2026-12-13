//! Running quietly in the background: one copy at a time, and when the microphone may be open.
use crate::assistant::Status;
use crate::orb::{State, View};
use crate::tray::{Icon, Tray};
use crate::{now, print};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_SWITCHDESKTOP, OpenInputDesktop};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::core::w;

/// False if the assistant is already running. The Python version uses the same name, so the two never run together.
pub fn only_copy() -> bool {
    unsafe {
        let made = CreateMutexW(None, false, w!("Local\\ClaudeVoiceAssistant")); // kept until the program ends
        made.is_ok() && GetLastError() != ERROR_ALREADY_EXISTS
    }
}
fn locked() -> bool {
    unsafe {
        match OpenInputDesktop(Default::default(), false, DESKTOP_ACCESS_FLAGS(DESKTOP_SWITCHDESKTOP.0)) {
            Ok(d) => {
                let _ = CloseDesktop(d);
                false
            }
            Err(_) => true,
        }
    }
}
/// Seconds since the keyboard or mouse was used.
fn idle_seconds() -> f64 {
    let mut i = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        let _ = GetLastInputInfo(&mut i);
        GetTickCount().wrapping_sub(i.dwTime) as f64 / 1000.0
    }
}
fn on_battery() -> bool {
    let mut b = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut b) }.is_ok() && b.ACLineStatus == 0
}

/// The user's switch for the whole of Hamza, worked by the orb and the tray icon.
pub struct Switch {
    status: Arc<Status>,
    off: AtomicBool,
    shown: AtomicBool,
    /// Tells `supervise` not to wait.
    changed: (Mutex<bool>, Condvar),
}
impl Switch {
    pub fn new(status: Arc<Status>, orb: bool) -> Arc<Switch> {
        Arc::new(Switch { status, off: AtomicBool::new(false), shown: AtomicBool::new(orb), changed: Default::default() })
    }
    pub fn is_off(&self) -> bool {
        self.off.load(Relaxed)
    }
    pub fn orb_shown(&self) -> bool {
        self.shown.load(Relaxed)
    }
    pub fn toggle_orb(&self) {
        self.shown.fetch_xor(true, Relaxed);
    }
    /// Not listening, whether the user switched it off or the microphone closed by itself.
    pub fn resting(&self) -> bool {
        self.is_off() || self.status.view().state == State::Off
    }
    /// Switch everything off, or on again. Also wakes a microphone that had closed by itself.
    pub fn toggle(&self) {
        let on = self.resting();
        self.off.store(!on, Relaxed);
        if !on {
            self.status.eye.switch(false); // off means that nothing listens and nothing watches
        }
        self.status.switched(on);
        *self.changed.0.lock().unwrap() = true;
        self.changed.1.notify_all();
    }
    pub fn camera_on(&self) -> bool {
        self.status.eye.is_on()
    }
    /// Hands and voice go together, so switching the camera on also switches Hamza on.
    pub fn toggle_camera(&self) {
        let on = !self.camera_on();
        if on && self.resting() {
            self.toggle();
        } else if on {
            self.status.switched(true); // listen at once
        }
        self.status.eye.switch(on);
    }
    fn wait(&self) {
        let changed = self.changed.0.lock().unwrap();
        *self.changed.1.wait_timeout_while(changed, Duration::from_millis(700), |c| !*c).unwrap().0 = false;
    }
    pub fn view(&self) -> View {
        let v = if self.is_off() { View::default() } else { self.status.view() };
        View { sight: self.status.eye.sight(), note: self.status.eye.note(), ..v }
    }
}

/// Note in the log when the conversation goes to sleep and wakes, which explains any silence.
pub fn log_phases(switch: &Switch) {
    let mut last = "";
    loop {
        let phase = match switch.view().state {
            State::Off => "microphone off",
            State::Asleep | State::Missed => "asleep, waiting for \"Hamza\"",
            _ => "awake",
        };
        if phase != last {
            last = phase;
            print(&format!("   ({} {phase})", chrono::Local::now().format("%H:%M:%S")));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Open or close the microphone as needed, and recover it after sleep or a change of headset.
/// Without a tray icon (the window), only the headset and the orb matter.
pub fn supervise(status: &Status, switch: &Switch, tray: Option<&Tray>) {
    let Some(voice) = &status.voice else { return };
    let mut connected = None;
    loop {
        let wanted = voice.wanted();
        let tired = || on_battery() && idle_seconds().min(now() - status.last_heard()) > 900.0;
        let away = locked() || (tray.is_some() && tired());
        status.eye.pause(away);
        let want = wanted.is_some() && !switch.is_off() && !(tray.is_some() && away);
        if voice.active() && wanted.as_ref().is_some_and(|w| voice.outdated(w)) {
            voice.shut(); // earphones came or went
        }
        if connected != Some(wanted.is_some()) {
            connected = Some(wanted.is_some());
            if wanted.is_none() {
                print("   (microphone not connected: waiting for it)");
            }
        }
        let stuck = voice.active() && now() - voice.last_mic.get() > 4.0;
        if voice.active() && (!want || stuck) {
            voice.shut();
        }
        if want && !voice.active() {
            if let Err(e) = voice.open() {
                print(&format!("   (microphone not available: {e:#})"));
                std::thread::sleep(Duration::from_secs(2));
            }
        }
        if let Some(t) = tray {
            t.show(match (&wanted, voice.active()) {
                (None, _) => Icon::NoMicrophone,
                (_, false) => Icon::Off,
                _ if now() < status.awake_until() => Icon::Talking,
                _ => Icon::Listening,
            });
        }
        switch.wait();
    }
}
