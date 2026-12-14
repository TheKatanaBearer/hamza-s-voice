//! The camera as a mouse: switched on and off from the orb, the tray or by voice, and closed whenever it is off.
use crate::camera::{Camera, Frame};
use crate::hands::Finder;
use crate::pointer::{Act, Pointer};
use crate::{now, print};
use anyhow::{Result, bail};
use common::Config;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// What the camera is doing, for the orb.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Sight {
    #[default]
    Off,
    /// On, but there is no open hand to follow.
    Looking,
    Following,
    Fist,
}
const ALL: [Sight; 4] = [Sight::Off, Sight::Looking, Sight::Following, Sight::Fist];

#[derive(Default)]
pub struct Eye {
    wanted: AtomicBool,
    /// Closed for now, because the PC is locked or nobody is there.
    paused: AtomicBool,
    /// Somebody is looking after the camera.
    ready: AtomicBool,
    sight: AtomicU8,
    /// Something to tell by the orb, and when that began.
    note: Mutex<(&'static str, f64)>,
}
impl Eye {
    pub fn is_on(&self) -> bool {
        self.wanted.load(Relaxed)
    }
    pub fn is_ready(&self) -> bool {
        self.ready.load(Relaxed)
    }
    pub fn switch(&self, on: bool) {
        self.wanted.store(on, Relaxed);
    }
    pub fn pause(&self, yes: bool) {
        self.paused.store(yes, Relaxed);
    }
    pub fn sight(&self) -> Sight {
        ALL[self.sight.load(Relaxed) as usize]
    }
    pub fn note(&self) -> &'static str {
        let n = self.note.lock().unwrap();
        if now() - n.1 < 6.0 { n.0 } else { "" }
    }
    fn tell(&self, note: &'static str) {
        *self.note.lock().unwrap() = (note, now());
    }
    fn open(&self) -> bool {
        self.is_on() && !self.paused.load(Relaxed)
    }
    fn see(&self, s: Sight) {
        self.sight.store(s as u8, Relaxed);
    }
}

/// Look after the camera for as long as the program runs. `failed` is called when it cannot be used.
pub fn run(eye: Arc<Eye>, cfg: Config, failed: impl Fn()) {
    eye.ready.store(true, Relaxed);
    let mut tries = 0;
    loop {
        if !eye.open() {
            if !eye.is_on() {
                tries = 0;
            }
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        let mut pictures = 0;
        let done = watch(&eye, &cfg, &mut pictures);
        let_go();
        eye.see(Sight::Off);
        let time = chrono::Local::now().format("%H:%M:%S");
        match done {
            Ok(()) => print(&format!("   ({time} camera off)")),
            Err(e) => {
                print(&format!("   ({time} camera problem: {e:#})"));
                // just after waking the PC, the camera needs a moment
                tries = if pictures > 100 { 1 } else { tries + 1 };
                if tries >= 3 {
                    eye.switch(false);
                    eye.tell("The camera cannot be used");
                    failed();
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

fn watch(eye: &Eye, cfg: &Config, pictures: &mut usize) -> Result<()> {
    let mut finder = Finder::new()?;
    let mut camera = Camera::open(cfg.camera.as_deref())?;
    let (mut f, mut pointer, mut screen) = (Frame::default(), None, Screen::default());
    while eye.open() {
        if !camera.read(&mut f)? {
            bail!("the camera stopped");
        }
        if *pictures == 0 {
            print(&format!("   ({} camera on: {}, {:?})", chrono::Local::now().format("%H:%M:%S"), camera.name, camera.size()));
            eye.tell("Camera on. Show me an open hand");
        }
        *pictures += 1;
        let hands = finder.look(&f)?;
        let cursor = cursor();
        // the screen the cursor is on; the real mouse takes it to another one
        let now_on = Screen::with(cursor);
        if now_on != screen || pointer.is_none() {
            let_go();
            screen = now_on;
            let picture = (f.w as f32, f.h as f32);
            pointer = Some(Pointer::new((screen.w as f32, screen.h as f32), picture, cfg.hand_speed, screen.inside(cursor)));
        }
        let p = pointer.as_mut().unwrap();
        for act in p.step(&hands, screen.inside(cursor), now()) {
            if let Err(e) = perform(act, &screen) {
                print(&format!("   ({e:#})"));
            }
        }
        eye.see(match (p.following(), p.fist()) {
            (_, true) => Sight::Fist,
            (true, _) => Sight::Following,
            _ => Sight::Looking,
        });
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Screen {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
impl Screen {
    fn with(p: POINT) -> Screen {
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            let _ = GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut m);
        }
        let r = m.rcMonitor;
        Screen { x: r.left, y: r.top, w: (r.right - r.left).max(1), h: (r.bottom - r.top).max(1) }
    }
    fn inside(&self, p: POINT) -> (f32, f32) {
        ((p.x - self.x) as f32, (p.y - self.y) as f32)
    }
}
fn cursor() -> POINT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}

/// The left button is being held down by a hand.
static HELD: AtomicBool = AtomicBool::new(false);
/// Never leave the mouse button down, whatever happens to the camera or the program.
pub fn let_go() {
    if HELD.swap(false, Relaxed) {
        let _ = mouse(&[button(MOUSEEVENTF_LEFTUP)]);
    }
}
fn perform(act: Act, screen: &Screen) -> Result<()> {
    match act {
        Act::Move(x, y) => mouse(&[to(screen.x + x.round() as i32, screen.y + y.round() as i32)]),
        Act::Press => {
            HELD.store(true, Relaxed);
            mouse(&[button(MOUSEEVENTF_LEFTDOWN)])
        }
        Act::Release => {
            let_go();
            Ok(())
        }
        Act::Scroll(by) => {
            let mut wheel = input(0, 0, MOUSEEVENTF_WHEEL);
            wheel.Anonymous.mi.mouseData = by as u32;
            mouse(&[wheel])
        }
        Act::RightClick => mouse(&[button(MOUSEEVENTF_RIGHTDOWN), button(MOUSEEVENTF_RIGHTUP)]),
    }
}
fn input(dx: i32, dy: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    let mi = MOUSEINPUT { dx, dy, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 };
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }
}
/// Buttons as the user has them: Windows swaps them for a left-handed mouse, also for made-up clicks.
fn button(flags: MOUSE_EVENT_FLAGS) -> INPUT {
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
    let flags = match flags {
        MOUSEEVENTF_LEFTDOWN if swapped => MOUSEEVENTF_RIGHTDOWN,
        MOUSEEVENTF_LEFTUP if swapped => MOUSEEVENTF_RIGHTUP,
        MOUSEEVENTF_RIGHTDOWN if swapped => MOUSEEVENTF_LEFTDOWN,
        MOUSEEVENTF_RIGHTUP if swapped => MOUSEEVENTF_LEFTUP,
        f => f,
    };
    input(0, 0, flags)
}
/// Real movement, unlike SetCursorPos: it drags things, and it counts as somebody using the PC.
fn to(x: i32, y: i32) -> INPUT {
    let (dx, dy) = unsafe {
        let part = |v: i32, start, size| {
            let (start, size) = (GetSystemMetrics(start), GetSystemMetrics(size).max(1) as i64);
            // the middle of the pixel, in 65536ths of all screens together
            (((v - start) as i64 * 65536 + 32768) / size) as i32
        };
        (part(x, SM_XVIRTUALSCREEN, SM_CXVIRTUALSCREEN), part(y, SM_YVIRTUALSCREEN, SM_CYVIRTUALSCREEN))
    };
    input(dx, dy, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK)
}
fn mouse(inputs: &[INPUT]) -> Result<()> {
    if unsafe { SendInput(inputs, size_of::<INPUT>() as i32) } as usize != inputs.len() {
        bail!("Windows blocked the mouse");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Moves the real cursor to where it already is: `cargo test --release -- --ignored`
    #[test]
    #[ignore]
    fn the_cursor_goes_exactly_where_it_is_sent() {
        common::win::dpi_aware();
        for _ in 0..20 {
            let before = cursor();
            mouse(&[to(before.x, before.y)]).unwrap();
            std::thread::sleep(Duration::from_millis(5));
            assert_eq!(cursor(), before);
        }
    }
}
