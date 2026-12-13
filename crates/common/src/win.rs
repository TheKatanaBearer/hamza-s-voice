//! Windows on the screen and simulated input. This was src/native.cs.
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Result, bail};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PWSTR};

fn ms(n: u64) {
    sleep(Duration::from_millis(n));
}

#[derive(Clone, Debug)]
pub struct Window {
    pub handle: isize,
    pub title: String,
    pub class: String,
    pub pid: u32,
    pub minimized: bool,
}
impl Window {
    pub fn hwnd(&self) -> HWND {
        hwnd(self.handle)
    }
    /// The program's name without ".exe", like "chrome".
    pub fn process(&self) -> String {
        let path = process_path(self.pid).unwrap_or_default();
        let name = path.rsplit('\\').next().unwrap_or_default();
        name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(name).to_string()
    }
}
pub fn hwnd(h: isize) -> HWND {
    HWND(h as *mut _)
}

pub fn dpi_aware() {
    unsafe {
        let _ = SetProcessDPIAware();
    }
}

pub fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut buf, mut n) = ([0u16; 1024], 1024u32);
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        ok.ok().map(|_| String::from_utf16_lossy(&buf[..n as usize]))
    }
}

pub fn info(h: HWND) -> Window {
    unsafe {
        let (mut t, mut c, mut pid) = ([0u16; 512], [0u16; 256], 0);
        let n = GetWindowTextW(h, &mut t) as usize;
        let m = GetClassNameW(h, &mut c) as usize;
        GetWindowThreadProcessId(h, Some(&mut pid));
        Window {
            handle: h.0 as isize,
            title: String::from_utf16_lossy(&t[..n]),
            class: String::from_utf16_lossy(&c[..m]),
            pid,
            minimized: IsIconic(h).as_bool(),
        }
    }
}
pub fn foreground() -> Window {
    info(unsafe { GetForegroundWindow() })
}

/// The open windows, front-most first.
pub fn list() -> Vec<Window> {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let mut cloaked = 0i32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
            if IsWindowVisible(h).as_bool() && cloaked == 0 {
                let w = info(h);
                if !w.title.is_empty() && w.class != "Progman" && w.class != "Shell_TrayWnd" {
                    (*(out.0 as *mut Vec<Window>)).push(w);
                }
            }
        }
        true.into()
    }
    let mut out: Vec<Window> = vec![];
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

pub fn show(h: HWND, cmd: SHOW_WINDOW_CMD) {
    unsafe {
        let _ = ShowWindowAsync(h, cmd);
    }
}
pub fn close(h: HWND) {
    unsafe {
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn focus(h: HWND) -> Result<bool> {
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return Ok(false);
        }
        if IsIconic(h).as_bool() {
            show(h, SW_RESTORE);
            ms(200);
        }
        for _ in 0..4 {
            if GetForegroundWindow() == h {
                break;
            }
            let (front, me) = (GetWindowThreadProcessId(GetForegroundWindow(), None), GetCurrentThreadId());
            // Windows only lets a background process take focus right after input, hence the no-op key (0xFF).
            key(0xFF, false)?;
            key(0xFF, true)?;
            let _ = AttachThreadInput(me, front, true);
            let _ = BringWindowToTop(h);
            let _ = SetForegroundWindow(h);
            let _ = AttachThreadInput(me, front, false);
            ms(150);
        }
        Ok(GetForegroundWindow() == h)
    }
}

fn send(input: INPUT) -> Result<()> {
    if unsafe { SendInput(&[input], size_of::<INPUT>() as i32) } != 1 {
        bail!("Windows blocked the input (the target may be running as administrator, or the PC is locked).");
    }
    Ok(())
}
fn keyboard(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}
pub fn key(vk: u16, up: bool) -> Result<()> {
    let extended = (0x21..=0x2E).contains(&vk) || vk == 0x5B || (0xAD..=0xB3).contains(&vk);
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    send(keyboard(vk, 0, flags))
}
/// Press these together, such as Ctrl, Shift and T.
pub fn chord(keys: &[u16]) -> Result<()> {
    for &k in keys {
        key(k, false)?;
        ms(15);
    }
    for &k in keys.iter().rev() {
        key(k, true)?;
        ms(10);
    }
    Ok(())
}
pub fn type_text(text: &str) -> Result<()> {
    for c in text.replace("\r\n", "\n").encode_utf16() {
        match c {
            0x0A => chord(&[0x0D])?,
            0x09 => chord(&[0x09])?,
            _ => {
                send(keyboard(0, c, KEYEVENTF_UNICODE))?;
                send(keyboard(0, c, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP))?;
                ms(4);
            }
        }
    }
    Ok(())
}
fn mouse(flags: MOUSE_EVENT_FLAGS, data: i32) -> Result<()> {
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    })
}
pub fn click(x: i32, y: i32, right: bool, count: u32) -> Result<()> {
    let (down, up) =
        if right { (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP) } else { (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP) };
    unsafe { SetCursorPos(x, y)? };
    ms(60);
    for _ in 0..count {
        mouse(down, 0)?;
        ms(30);
        mouse(up, 0)?;
        ms(60);
    }
    Ok(())
}
pub fn scroll(notches: i32) -> Result<()> {
    mouse(MOUSEEVENTF_WHEEL, notches * 120)
}
