//! Screenshots.
use crate::Args;
use anyhow::{Context, Result, bail};
use common::{win, workspace};
use image::{RgbImage, imageops};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;

/// The pixels of this part of the screen.
fn grab(r: RECT) -> Result<RgbImage> {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let before = SelectObject(memory, bitmap.into());
        let copied = BitBlt(memory, 0, 0, w, h, Some(screen), r.left, r.top, SRCCOPY);
        SelectObject(memory, before);
        let mut head = BITMAPINFO::default();
        head.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top row first
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let rows = GetDIBits(memory, bitmap, 0, h as u32, Some(pixels.as_mut_ptr().cast()), &mut head, DIB_RGB_COLORS);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        copied.context("The screen cannot be captured (is the PC locked?)")?;
        if rows == 0 {
            bail!("The screen cannot be captured.");
        }
    }
    let rgb = pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    RgbImage::from_raw(w as u32, h as u32, rgb).context("an empty picture")
}

pub fn run(a: &Args) -> Result<()> {
    if !matches!(a.action(), "shot" | "") {
        println!("usage: shot [screen|window]");
        return Ok(());
    }
    win::dpi_aware();
    let w = win::foreground();
    let mut b = unsafe {
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(MonitorFromWindow(w.hwnd(), MONITOR_DEFAULTTOPRIMARY), &mut m).ok()?;
        m.rcMonitor
    };
    if a.at(1).eq_ignore_ascii_case("window") {
        let mut r = RECT::default();
        unsafe {
            let size = size_of::<RECT>() as u32;
            DwmGetWindowAttribute(w.hwnd(), DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, size)?;
        }
        b = RECT {
            left: b.left.max(r.left),
            top: b.top.max(r.top),
            right: b.right.min(r.right),
            bottom: b.bottom.min(r.bottom),
        };
        if b.right <= b.left || b.bottom <= b.top {
            bail!("That window is not on the screen.");
        }
    }
    let shot = grab(b)?;
    let scale = (shot.width() as f64 / 1400.0).max(1.0);
    let size = |n: u32| ((n as f64 / scale) as u32).max(1);
    let shot = if scale > 1.0 {
        imageops::resize(&shot, size(shot.width()), size(shot.height()), imageops::FilterType::CatmullRom)
    } else {
        shot
    };
    shot.save(workspace().join("screen.png"))?;
    let place = serde_json::json!({ "left": b.left, "top": b.top, "scale": scale });
    std::fs::write(workspace().join("screen.json"), place.to_string())?;
    println!(
        "Saved workspace/screen.png ({} x {}). Read that file to see it. Active window: {}",
        shot.width(),
        shot.height(),
        w.title
    );
    Ok(())
}
