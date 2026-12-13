//! Finding open windows by spoken name.
use anyhow::{Result, bail};
use common::win::{self, Window};
use std::{thread::sleep, time::Duration};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::core::HSTRING;

const ALIAS: [(&str, &str); 8] = [
    ("vs code", "Visual Studio Code"),
    ("vscode", "Visual Studio Code"),
    ("chrome", "Google Chrome"),
    ("edge", "Microsoft Edge"),
    ("explorer", "File Explorer"),
    ("files", "File Explorer"),
    ("terminal", "Terminal"),
    ("calc", "Calculator"),
];
pub fn full_name(n: &str) -> String {
    ALIAS.iter().find(|(a, _)| a.eq_ignore_ascii_case(n)).map_or(n, |(_, f)| f).to_lowercase()
}

/// What a program calls itself, such as "Google Chrome".
fn description(path: &str) -> Option<String> {
    unsafe {
        let file = HSTRING::from(path);
        let n = GetFileVersionInfoSizeW(&file, None);
        if n == 0 {
            return None;
        }
        let mut data = vec![0u8; n as usize];
        GetFileVersionInfoW(&file, None, n, data.as_mut_ptr().cast()).ok()?;
        let (mut at, mut len) = (std::ptr::null_mut(), 0u32);
        let languages = HSTRING::from(r"\VarFileInfo\Translation");
        if !VerQueryValueW(data.as_ptr().cast(), &languages, &mut at, &mut len).as_bool() || len < 4 {
            return None;
        }
        let lang = std::slice::from_raw_parts(at as *const u16, 2);
        let key = HSTRING::from(format!(r"\StringFileInfo\{:04x}{:04x}\FileDescription", lang[0], lang[1]));
        if !VerQueryValueW(data.as_ptr().cast(), &key, &mut at, &mut len).as_bool() || len == 0 {
            return None;
        }
        let text = std::slice::from_raw_parts(at as *const u16, len as usize);
        Some(String::from_utf16_lossy(text).trim_end_matches('\0').to_string())
    }
}

/// The open windows that fit the name best: by program, then by part of its name, then by title.
pub fn find(name: &str) -> Vec<Window> {
    let (n, full) = (name.to_lowercase(), full_name(name));
    let all: Vec<_> = win::list()
        .into_iter()
        .map(|w| {
            let app = win::process_path(w.pid).and_then(|p| description(&p)).unwrap_or_default().to_lowercase();
            (w.process().to_lowercase(), app, w.title.to_lowercase(), w)
        })
        .collect();
    let tests: [&dyn Fn(&str, &str, &str) -> bool; 3] = [
        &|process, app, _| process == n || app == full,
        &|process, app, _| app.contains(&full) || process.contains(&n),
        &|_, _, title| title.contains(&full) || title.contains(&n),
    ];
    for fits in tests {
        let found: Vec<_> = all.iter().filter(|(p, a, t, _)| fits(p, a, t)).map(|x| x.3.clone()).collect();
        if !found.is_empty() {
            return found;
        }
    }
    vec![]
}

/// Focus the named window in the same step as the action, so another app cannot slip in between.
pub fn focus_named(name: &str) -> Result<()> {
    let found = find(name);
    let Some(w) = found.first() else { bail!("No open window matches '{name}'.") };
    if !win::focus(w.hwnd())? {
        bail!("Could not bring '{}' to the front, so nothing was done.", w.title);
    }
    sleep(Duration::from_millis(250));
    Ok(())
}
