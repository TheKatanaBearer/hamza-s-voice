//! Keyboard and mouse.
use crate::{Args, breaks, gate::confirm, ui::*, windows_by_name::focus_named};
use anyhow::{Context, Result, bail};
use common::{win, workspace};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::core::Interface;

struct Control {
    name: String,
    kind: &'static str,
    enabled: bool,
    rect: RECT,
    element: IUIAutomationElement,
}

/// The things in the window that can be clicked or typed in, by name.
fn controls(handle: isize) -> Result<Vec<Control>> {
    let kinds = [
        UIA_ButtonControlTypeId,
        UIA_HyperlinkControlTypeId,
        UIA_MenuItemControlTypeId,
        UIA_TabItemControlTypeId,
        UIA_CheckBoxControlTypeId,
        UIA_RadioButtonControlTypeId,
        UIA_ListItemControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_ComboBoxControlTypeId,
        UIA_EditControlTypeId,
        UIA_SplitButtonControlTypeId,
        UIA_DataItemControlTypeId,
    ];
    let mut out = vec![];
    unsafe {
        let a = automation()?;
        let conditions = kinds
            .iter()
            .map(|k| Ok(Some(a.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(k.0))?)))
            .collect::<Result<Vec<_>>>()?;
        let any = a.CreateOrConditionFromNativeArray(&conditions)?;
        let cache = a.CreateCacheRequest()?;
        for p in [
            UIA_NamePropertyId,
            UIA_ControlTypePropertyId,
            UIA_BoundingRectanglePropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_IsEnabledPropertyId,
        ] {
            cache.AddProperty(p)?;
        }
        let all = a.ElementFromHandle(win::hwnd(handle))?.FindAllBuildCache(TreeScope_Descendants, &any, &cache)?;
        for i in 0..all.Length()? {
            let e = all.GetElement(i)?;
            let (name, rect) = (e.CachedName()?.to_string(), e.CachedBoundingRectangle()?);
            let seen = !e.CachedIsOffscreen()?.as_bool() && rect.right > rect.left && rect.bottom > rect.top;
            if !name.is_empty() && seen {
                out.push(Control {
                    name,
                    kind: control_type(e.CachedControlType()?),
                    enabled: e.CachedIsEnabled()?.as_bool(),
                    rect,
                    element: e,
                });
            }
        }
    }
    Ok(out)
}

const USAGE: &str = "usage: type <text> | keys <combo> | click|rightclick|doubleclick <name> | controls [filter] | clickat <x> <y> [left|right|double] | scroll up|down [n] | target";

pub fn run(args: &Args) -> Result<()> {
    let (action, a, b, c) = (args.action(), args.at(1), args.at(2), args.at(3));
    if !matches!(
        action,
        "target" | "type" | "keys" | "controls" | "click" | "rightclick" | "doubleclick" | "clickat" | "scroll"
    ) {
        println!("{USAGE}");
        return Ok(());
    }
    win::dpi_aware();
    if let Some(h) = args.hwnd(4) {
        focus_approved(h)?;
    } else if let Some(w) = &args.window {
        focus_named(w)?;
    }
    let t = target();
    let place = if t.title.is_empty() { "the active window".to_string() } else { format!("'{}'", t.title) };
    let gate = |why: Option<String>, what: String| -> Result<()> {
        let Some(why) = why else { return Ok(()) };
        let mut exact = args.exact(4);
        exact.push(t.handle.to_string());
        confirm(&format!("{what} in {place}, because {why}."), "input", exact)
    };
    let cannot_undo = || Some("that button may do something that cannot be undone".to_string());
    match action {
        "target" => println!("Active window: {} [{}]; focused: {} ({})", t.title, t.process, t.focus, t.focus_type),
        "type" => {
            let text = breaks(a, "\n");
            gate(type_risk(&t, &text), format!("Type: {text}"))?;
            win::type_text(&text)?;
            println!("Typed {} characters into {place}.", text.chars().count());
        }
        "keys" => {
            gate(key_risk(&t, a), format!("Press {a}"))?;
            send_combo(a)?;
            println!("Pressed {a} in {place}.");
        }
        "controls" => {
            let wanted = a.to_lowercase();
            let list: Vec<_> =
                controls(t.handle)?.into_iter().filter(|c| c.name.to_lowercase().contains(&wanted)).collect();
            println!("Controls in {place}:");
            for c in list.iter().take(120) {
                println!("{}: {}", c.kind, c.name.split_whitespace().collect::<Vec<_>>().join(" "));
            }
            if list.is_empty() {
                println!("None found. Use screen shot, then clickat.");
            }
        }
        "click" | "rightclick" | "doubleclick" => {
            if a.is_empty() {
                bail!("Give the name of the control.");
            }
            let (list, wanted) = (controls(t.handle)?, a.to_lowercase());
            let pick = |fits: &dyn Fn(&str) -> bool| list.iter().find(|c| c.enabled && fits(&c.name.to_lowercase()));
            let m = pick(&|n| n == wanted)
                .or_else(|| pick(&|n| n.starts_with(&wanted)))
                .or_else(|| pick(&|n| n.contains(&wanted)))
                .with_context(|| format!("No control named '{a}' in {place}. Try: controls, or a screenshot and clickat."))?;
            let why = if is_terminal(&t) {
                Some("it is in a command window or launcher".into())
            } else if is(RISKY_NAME, &m.name) {
                cannot_undo()
            } else {
                None
            };
            gate(why, format!("{action} the {} '{}'", m.kind, m.name))?;
            let press = (action == "click" && !matches!(m.kind, "Edit" | "ListItem" | "TreeItem" | "DataItem"))
                .then(|| unsafe {
                    m.element.GetCurrentPattern(UIA_InvokePatternId).ok()?.cast::<IUIAutomationInvokePattern>().ok()
                })
                .flatten();
            match press {
                Some(p) => unsafe { p.Invoke()? },
                None => win::click(
                    (m.rect.left + m.rect.right) / 2,
                    (m.rect.top + m.rect.bottom) / 2,
                    action == "rightclick",
                    if action == "doubleclick" { 2 } else { 1 },
                )?,
            }
            println!("{action} on {} '{}' in {place}.", m.kind, m.name);
        }
        "clickat" => {
            // a, b = pixel position in the last screenshot
            let shot = std::fs::read_to_string(workspace().join("screen.json")).context("Take a screenshot first.")?;
            let shot: serde_json::Value = serde_json::from_str(&shot)?;
            let number = |s: &str| s.parse::<f64>().with_context(|| format!("'{s}' is not a position."));
            let of = |k: &str| shot[k].as_f64().unwrap_or(0.0);
            let x = (of("left") + number(a)? * of("scale")).round() as i32;
            let y = (of("top") + number(b)? * of("scale")).round() as i32;
            let name = automation()
                .and_then(|u| Ok(unsafe { u.ElementFromPoint(POINT { x, y })?.CurrentName()?.to_string() }))
                .unwrap_or_default();
            let why = if is_terminal(&t) {
                Some("it is in a command window".into())
            } else if is(RISKY_NAME, &name) && name.chars().count() < 80 {
                cannot_undo()
            } else {
                None
            };
            gate(why, format!("Click '{name}' at {a}, {b}"))?;
            win::click(x, y, c == "right", if c == "double" { 2 } else { 1 })?;
            let on = if name.is_empty() { String::new() } else { format!(" on '{name}'") };
            println!("Clicked at {a}, {b}{on}. Take another screenshot to check the result.");
        }
        _ => {
            let n: i32 = if b.is_empty() { 5 } else { b.parse().context("Give a number of notches.")? };
            win::scroll(if a == "up" { n } else { -n })?;
            println!("Scrolled {a}.");
        }
    }
    Ok(())
}
