//! Icon by the clock: orange = listening for "Hamza", green = in conversation, grey = microphone off.
use crate::background::Switch;
use anyhow::{Result, bail};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Off,
    Listening,
    Talking,
    NoMicrophone,
}
impl Icon {
    const ALL: [Icon; 4] = [Icon::Off, Icon::Listening, Icon::Talking, Icon::NoMicrophone];
    fn look(self) -> ([u8; 3], &'static str) {
        match self {
            Icon::Off => ([0x8a, 0x8a, 0x8a], "Hamza: microphone off"),
            Icon::Listening => ([0xd9, 0x77, 0x57], "Hamza: say \"Hamza\""),
            Icon::Talking => ([0x3f, 0xa6, 0x6a], "Hamza: in conversation"),
            Icon::NoMicrophone => ([0x8a, 0x8a, 0x8a], "Hamza: microphone not connected"),
        }
    }
}

const SIZE: i32 = 32;
/// A microphone on a coloured disc.
fn picture(colour: [u8; 3]) -> Result<HICON> {
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    for (i, p) in pixels.chunks_exact_mut(4).enumerate() {
        // as if it were 64 wide
        let (x, y) = ((i as i32 % SIZE) as f32 * 2.0 + 1.0, (i as i32 / SIZE) as f32 * 2.0 + 1.0);
        let cover = |away: f32| (0.5 - away / 2.0).clamp(0.0, 1.0);
        let disc = cover((x - 32.0).hypot(y - 32.0) - 30.0);
        let capsule = cover((x - 32.0).hypot(y - y.clamp(20.0, 31.0)) - 7.0);
        let arc = if y > 33.0 { cover(((x - 32.0).hypot(y - 33.0) - 13.0).abs() - 2.0) } else { 0.0 };
        let stem = cover(((x - 32.0).abs() - 2.0).max((y - 49.5).abs() - 3.5));
        let white = capsule.max(arc).max(stem);
        for k in 0..3 {
            let c = colour[2 - k] as f32;
            p[k] = (c + (255.0 - c) * white) as u8;
        }
        p[3] = (disc * 255.0) as u8;
    }
    Ok(unsafe { CreateIcon(None, SIZE, SIZE, 1, 32, vec![0u8; (SIZE * SIZE / 8) as usize].as_ptr(), pixels.as_ptr())? })
}

const CALLBACK: u32 = WM_APP + 1;
const UPDATE: u32 = WM_APP + 2;
const TOGGLE: usize = 1;
const SHOW_ORB: usize = 2;
const QUIT: usize = 3;
const CAMERA: usize = 4;

struct Inside {
    switch: Arc<Switch>,
    quit: Box<dyn Fn() + Send + Sync>,
    icons: Vec<isize>,
    state: AtomicU8,
    restarted: u32,
}
static INSIDE: OnceLock<Inside> = OnceLock::new();

fn notify(h: HWND, what: NOTIFY_ICON_MESSAGE) {
    let Some(me) = INSIDE.get() else { return };
    let n = me.state.load(Relaxed) as usize;
    let mut d = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: h,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: CALLBACK,
        hIcon: HICON(me.icons[n] as *mut _),
        ..Default::default()
    };
    for (to, c) in d.szTip.iter_mut().take(127).zip(Icon::ALL[n].look().1.encode_utf16()) {
        *to = c;
    }
    unsafe {
        let _ = Shell_NotifyIconW(what, &d);
    }
}

fn menu(h: HWND, me: &Inside) -> Result<()> {
    unsafe {
        let m = CreatePopupMenu()?;
        let tick = |on| if on { MF_STRING | MF_CHECKED } else { MF_STRING };
        AppendMenuW(m, tick(me.switch.is_off()), TOGGLE, w!("Microphone off"))?;
        AppendMenuW(m, tick(me.switch.camera_on()), CAMERA, w!("Camera on (control by hand)"))?;
        AppendMenuW(m, tick(me.switch.orb_shown()), SHOW_ORB, w!("Show orb"))?;
        AppendMenuW(m, MF_STRING, QUIT, w!("Quit Hamza"))?;
        SetMenuDefaultItem(m, TOGGLE as u32, 0)?;
        let mut p = POINT::default();
        GetCursorPos(&mut p)?;
        let _ = SetForegroundWindow(h); // or the menu would not close when clicking elsewhere
        let chosen = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, None, h, None);
        let _ = DestroyMenu(m);
        match chosen.0 as usize {
            TOGGLE => me.switch.toggle(),
            CAMERA => me.switch.toggle_camera(),
            SHOW_ORB => me.switch.toggle_orb(),
            QUIT => {
                notify(h, NIM_DELETE);
                (me.quit)();
            }
            _ => {}
        }
    }
    Ok(())
}

unsafe extern "system" fn on_message(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(me) = INSIDE.get() else { return unsafe { DefWindowProcW(h, msg, wp, lp) } };
    match msg {
        CALLBACK => match lp.0 as u32 {
            WM_LBUTTONUP => me.switch.toggle(),
            WM_RBUTTONUP => drop(menu(h, me)),
            _ => {}
        },
        UPDATE => notify(h, NIM_MODIFY),
        m if m == me.restarted => notify(h, NIM_ADD), // Explorer started again and forgot the icon
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    LRESULT(0)
}

pub struct Tray(isize);
impl Tray {
    pub fn new(switch: Arc<Switch>, quit: impl Fn() + Send + Sync + 'static) -> Result<Tray> {
        let icons = Icon::ALL.iter().map(|i| Ok(picture(i.look().0)?.0 as isize)).collect::<Result<Vec<_>>>()?;
        let restarted = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let inside = Inside { switch, quit: Box::new(quit), icons, state: AtomicU8::new(0), restarted };
        if INSIDE.set(inside).is_err() {
            bail!("there is already a tray icon");
        }
        let (tell, ready) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            let make = || -> Result<HWND> {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(on_message),
                    hInstance: GetModuleHandleW(None)?.into(),
                    lpszClassName: w!("HamzaTray"),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let (style, plain) = (WINDOW_EX_STYLE(0), WS_POPUP);
                Ok(CreateWindowExW(style, w!("HamzaTray"), w!(""), plain, 0, 0, 0, 0, None, None, Some(class.hInstance), None)?)
            };
            let made = make();
            if let Ok(h) = &made {
                notify(*h, NIM_ADD);
            }
            let ok = made.is_ok();
            let _ = tell.send(made.map(|h| h.0 as isize));
            let mut msg = MSG::default();
            while ok && GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        });
        Ok(Tray(ready.recv()??))
    }
    pub fn show(&self, icon: Icon) {
        let Some(me) = INSIDE.get() else { return };
        let n = Icon::ALL.iter().position(|i| *i == icon).unwrap_or(0) as u8;
        if me.state.swap(n, Relaxed) != n {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.0 as *mut _)), UPDATE, WPARAM(0), LPARAM(0));
            }
        }
    }
    pub fn remove(&self) {
        notify(HWND(self.0 as *mut _), NIM_DELETE);
    }
}
