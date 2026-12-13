//! What a click on the orb offers: Hamza off or on, the camera off or on.
use crate::background::Switch;
use crate::print;
use anyhow::Result;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const HAMZA: usize = 1;
const CAMERA: usize = 2;

/// On its own thread, so that the orb goes on moving behind it.
pub fn open(switch: &Arc<Switch>) {
    static OPEN: AtomicBool = AtomicBool::new(false);
    if OPEN.swap(true, Relaxed) {
        return;
    }
    let switch = switch.clone();
    std::thread::spawn(move || {
        let chosen = ask(&switch);
        OPEN.store(false, Relaxed);
        match chosen {
            Ok(HAMZA) => switch.toggle(),
            Ok(CAMERA) => switch.toggle_camera(),
            Ok(_) => {}
            Err(e) => print(&format!("   (menu problem: {e:#})")),
        }
    });
}

fn ask(switch: &Switch) -> Result<usize> {
    unsafe {
        let me = Some(GetModuleHandleW(None)?.into());
        // a menu must belong to a window of the same thread
        let owner = CreateWindowExW(WS_EX_TOOLWINDOW, w!("Static"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, me, None)?;
        let m = CreatePopupMenu()?;
        let off = switch.resting();
        AppendMenuW(m, MF_STRING, HAMZA, if off { w!("Turn Hamza on") } else { w!("Turn Hamza off") })?;
        AppendMenuW(m, MF_STRING, CAMERA, if switch.camera_on() { w!("Turn camera off") } else { w!("Turn camera on") })?;
        let mut p = POINT::default();
        GetCursorPos(&mut p)?;
        let before = GetForegroundWindow();
        let _ = SetForegroundWindow(owner); // or the menu would not close when clicking elsewhere
        let chosen = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, None, owner, None);
        // give the keyboard back to what the user was typing in, unless they clicked on something else
        if GetForegroundWindow() == owner && !before.is_invalid() {
            let _ = SetForegroundWindow(before);
        }
        let _ = DestroyMenu(m);
        let _ = DestroyWindow(owner);
        Ok(chosen.0 as usize)
    }
}
