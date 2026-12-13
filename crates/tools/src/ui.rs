//! What is on screen right now, and the rules for which input needs a spoken yes.
use anyhow::{Result, bail};
use common::win;
use regex::Regex;
use std::{thread::sleep, time::Duration};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::Accessibility::*;

pub const RISKY_NAME: &str = r"(?i)\b(send|reply|post|publish|tweet|share|submit|delete|remove|erase|discard|clear|empty|uninstall|install|update|upgrade|buy|pay|payment|purchase|order|checkout|check out|subscribe|donate|transfer|format|reset|restore|shut ?down|restart|replace|overwrite|confirm|merge|unfriend|block)\b|don.t save|^\W*(yes|ok|allow|run|accept|agree|continue|apply|finish|next)\b";
const TERMINALS: &str = r"(?i)^(cmd|powershell|pwsh|WindowsTerminal|OpenConsole|conhost|mintty|bash|wsl|ubuntu|regedit|mmc|python|node|putty)$";
const MESSAGING: &str = r"(?i)whatsapp|messenger|telegram|discord|slack|teams|outlook|gmail|mail|signal|skype|instagram|facebook|linkedin|twitter|\bX\b|chatgpt|checkout|payment|zoom";

pub fn is(pattern: &str, text: &str) -> bool {
    Regex::new(pattern).expect("a valid pattern").is_match(text)
}

pub fn automation() -> Result<IUIAutomation> {
    common::disp::init();
    Ok(unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)? })
}

pub fn control_type(id: UIA_CONTROLTYPE_ID) -> &'static str {
    const NAMES: [&str; 41] = [
        "Button", "Calendar", "CheckBox", "ComboBox", "Edit", "Hyperlink", "Image", "ListItem", "List", "Menu", "MenuBar",
        "MenuItem", "ProgressBar", "RadioButton", "ScrollBar", "Slider", "Spinner", "StatusBar", "Tab", "TabItem", "Text",
        "ToolBar", "ToolTip", "Tree", "TreeItem", "Custom", "Group", "Thumb", "DataGrid", "DataItem", "Document", "SplitButton",
        "Window", "Pane", "Header", "HeaderItem", "Table", "TitleBar", "Separator", "SemanticZoom", "AppBar",
    ];
    NAMES.get((id.0 - 50000) as usize).copied().unwrap_or("")
}

/// The window and the control that input would go to.
#[derive(Default, Clone, Debug)]
pub struct Target {
    pub handle: isize,
    pub title: String,
    pub class: String,
    pub process: String,
    pub focus: String,
    pub focus_type: String,
}
pub fn target() -> Target {
    let w = win::foreground();
    let (mut focus, mut focus_type) = (String::new(), String::new());
    if let Ok(e) = automation().and_then(|a| Ok(unsafe { a.GetFocusedElement()? })) {
        unsafe {
            focus = e.CurrentName().map(|n| n.to_string()).unwrap_or_default();
            focus_type = e.CurrentControlType().map(control_type).unwrap_or_default().into();
        }
    }
    Target { handle: w.handle, process: w.process(), title: w.title, class: w.class, focus, focus_type }
}

pub fn is_terminal(t: &Target) -> bool {
    is(TERMINALS, &t.process)
        || is("(?i)terminal", &t.focus)
        || (t.class == "#32770" && t.title.eq_ignore_ascii_case("Run"))
        || is("(?i)^(SearchHost|StartMenuExperienceHost|SearchApp)$", &t.process)
}

/// One spelling for each key, so that "Return" is judged like "Enter" and "ctrl + del" like "ctrl+delete".
pub fn tidy(combo: &str) -> String {
    let keys = combo.to_lowercase();
    keys.split('+')
        .map(|k| match k.trim() {
            "return" => "enter",
            "control" => "ctrl",
            "windows" => "win",
            "del" => "delete",
            "escape" => "esc",
            k => k,
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Why this key press needs a yes, if it does.
pub fn key_risk(t: &Target, combo: &str) -> Option<String> {
    let k = &tidy(combo);
    let dialog = t.class == "#32770";
    if is_terminal(t) {
        return Some("it goes to a command window or launcher".into());
    }
    if is(r"(^|\+)enter$", k) {
        if is("ctrl|alt", k) {
            return Some("that shortcut usually sends or submits".into());
        }
        if is(MESSAGING, &t.title) || is(MESSAGING, &t.process) {
            return Some("it may send a message or submit a form".into());
        }
    }
    if is("^(enter|space)$", k) {
        if dialog {
            return Some("it answers a dialog box".into());
        }
        if is("Button|Hyperlink|MenuItem", &t.focus_type) && is(RISKY_NAME, &t.focus) {
            return Some(format!("it presses '{}'", t.focus));
        }
    }
    if dialog && is(r"^(alt\+)?[a-z]$", k) {
        return Some("it answers a dialog box".into());
    }
    if is(r"(^|\+)delete$", k) && (!is("Edit|Document", &t.focus_type) || k.contains("shift")) {
        return Some("it may delete something".into());
    }
    if is(r"^(ctrl|win)\+d$", k) && t.process.eq_ignore_ascii_case("explorer") {
        return Some("it may delete something".into());
    }
    if is(r"^win\+(x|l)$", k) || k == "ctrl+alt+delete" {
        return Some("it controls Windows itself".into());
    }
    None
}

pub fn type_risk(t: &Target, text: &str) -> Option<String> {
    if is_terminal(t) {
        return Some("it goes to a command window or launcher".into());
    }
    if text.contains('\n') { key_risk(t, "enter") } else { None }
}

fn key_code(k: &str) -> Option<u16> {
    Some(match k {
        "ctrl" => 0x11,
        "shift" => 0x10,
        "alt" => 0x12,
        "win" => 0x5B,
        "enter" => 0x0D,
        "tab" => 0x09,
        "esc" => 0x1B,
        "space" => 0x20,
        "backspace" => 0x08,
        "delete" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "printscreen" => 0x2C,
        "capslock" => 0x14,
        "plus" | "=" => 0xBB,
        "minus" | "-" => 0xBD,
        "comma" | "," => 0xBC,
        "period" | "." => 0xBE,
        "slash" | "/" => 0xBF,
        "semicolon" | ";" => 0xBA,
        "quote" | "'" => 0xDE,
        "backquote" | "`" => 0xC0,
        "[" => 0xDB,
        "]" => 0xDD,
        "\\" => 0xDC,
        _ => {
            let b = k.as_bytes();
            if b.len() == 1 && b[0].is_ascii_alphanumeric() {
                return Some(b[0].to_ascii_uppercase() as u16);
            }
            let n: u16 = k.strip_prefix('f')?.parse().ok()?;
            return (1..=12).contains(&n).then_some(0x6F + n);
        }
    })
}

pub fn send_combo(combo: &str) -> Result<()> {
    let mut codes = vec![];
    for k in tidy(combo).split('+') {
        let Some(c) = key_code(k) else { bail!("Unknown key '{k}'. Example: ctrl+shift+t, alt+tab, f5, enter.") };
        codes.push(c);
    }
    win::chord(&codes)
}

/// Re-focus the window an approved action was meant for; never act on a different one.
pub fn focus_approved(handle: isize) -> Result<()> {
    if !win::focus(win::hwnd(handle))? {
        bail!("The target window is gone or could not be focused, so nothing was done.");
    }
    sleep(Duration::from_millis(200));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(process: &str, title: &str, class: &str, focus: &str, focus_type: &str) -> Target {
        let [title, class, process, focus, focus_type] = [title, class, process, focus, focus_type].map(String::from);
        Target { handle: 0, title, class, process, focus, focus_type }
    }
    #[test]
    fn which_keys_need_a_yes() {
        let notes = t("notepad", "Untitled - Notepad", "Notepad", "Text editor", "Document");
        let chat = t("chrome", "WhatsApp - Google Chrome", "Chrome_WidgetWin_1", "Type a message", "Edit");
        let dialog = t("notepad", "Notepad", "#32770", "Save", "Button");
        let files = t("explorer", "Downloads", "CabinetWClass", "a.txt", "ListItem");
        let shell = t("cmd", "Git CMD", "ConsoleWindowClass", "", "");
        for (target, key, risky) in [
            (&notes, "enter", false),
            (&notes, "ctrl+s", false),
            (&notes, "ctrl+enter", true),
            (&notes, "delete", false),
            (&notes, "shift+del", true),
            (&notes, "win+l", true),
            (&chat, "enter", true),
            (&chat, "Return", true),
            (&chat, "shift + enter", true),
            (&chat, "a", false),
            (&dialog, "enter", true),
            (&dialog, "alt+n", true),
            (&dialog, "tab", false),
            (&files, "delete", true),
            (&files, "ctrl+d", true),
            (&files, "f5", false),
            (&shell, "a", true),
        ] {
            assert_eq!(key_risk(target, key).is_some(), risky, "{key} in {}", target.title);
        }
        assert!(key_risk(&t("app", "x", "c", "Send", "Button"), "space").is_some());
        assert!(type_risk(&chat, "hello").is_none());
        assert!(type_risk(&chat, "hello\n").is_some());
        assert!(type_risk(&shell, "dir").is_some());
    }
    #[test]
    fn risky_buttons() {
        for n in ["Send", "Don't Save", "Don’t save", "Yes", "OK", "Delete file", "Shut down"] {
            assert!(is(RISKY_NAME, n), "{n}");
        }
        for n in ["Bold", "Sender", "Open", "Back", "Not OK"] {
            assert!(!is(RISKY_NAME, n), "{n}");
        }
    }
    #[test]
    fn keys() {
        assert_eq!(key_code("f12"), Some(0x7B));
        assert_eq!(key_code("f13"), None);
        assert_eq!(key_code("t"), Some(0x54));
        assert_eq!(key_code(""), None);
    }
}
