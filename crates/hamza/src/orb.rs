//! The orb: a small picture on the screen of what Hamza is doing, with the words it is hearing.
//!
//! It stays on top of other windows. A click on it opens a menu to switch Hamza and the camera off or on. It is
//! left out of screenshots.
use crate::eye::Sight;
use anyhow::{Context, Result, bail};
use fontdue::{Font, FontSettings};
use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum State {
    #[default]
    Off,
    Asleep,
    /// Asleep, and something was said that did not have its name in it.
    Missed,
    /// Somebody spoke, too quietly to be sure it was the user.
    Faint,
    Listening,
    Hearing,
    Thinking,
    Working,
    Asking,
    Speaking,
}
/// What to show: the state, words, how much of the conversation time is left, and loudness.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct View {
    pub state: State,
    pub text: String,
    pub left: f64,
    pub level: f64,
    pub sight: Sight,
    /// Shown instead of the state's own words.
    pub note: &'static str,
}

type Colour = [f32; 3];
struct Look {
    one: Colour,
    two: Colour,
    size: f32,
    label: &'static str,
}
impl State {
    fn look(self) -> Look {
        let l = |one: [u8; 3], two: [u8; 3], size, label| Look { one: one.map(f32::from), two: two.map(f32::from), size, label };
        match self {
            State::Off => l([120, 124, 132], [84, 88, 96], 0.58, ""),
            State::Asleep => l([217, 119, 87], [150, 72, 60], 0.58, ""),
            State::Missed => l([217, 119, 87], [150, 72, 60], 0.62, "Asleep. Say \"Hamza\" first"),
            State::Faint => l([226, 178, 74], [190, 110, 50], 0.62, "Too quiet to be sure that was you"),
            State::Listening => l([86, 204, 140], [30, 140, 130], 0.66, "Listening"),
            State::Hearing => l([90, 190, 255], [50, 110, 235], 0.80, "Hearing you"),
            State::Thinking => l([190, 130, 255], [104, 78, 230], 0.72, "Thinking"),
            State::Working => l([255, 190, 92], [238, 116, 70], 0.72, "Working on it"),
            State::Asking => l([255, 214, 102], [236, 150, 50], 0.72, "Waiting for a yes or no"),
            State::Speaking => l([110, 232, 190], [44, 160, 220], 0.80, "Speaking"),
        }
    }
    /// Drawn once, so waiting costs no processor time.
    fn still(self) -> bool {
        matches!(self, State::Off | State::Asleep)
    }
    /// Drawn less often.
    fn calm(self) -> bool {
        matches!(self, State::Listening | State::Asking | State::Missed | State::Faint)
    }
}

// before display scaling
const ORB: f32 = 112.0;
const WIDTH: f32 = 470.0;
const HEIGHT: f32 = 132.0;
const GAP: f32 = 10.0;

/// A picture with colours 0..255 and alpha 0..1, not multiplied.
#[derive(Clone)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub pixels: Vec<[f32; 4]>,
}
impl Image {
    fn new(w: usize, h: usize, fill: [f32; 4]) -> Image {
        Image { w, h, pixels: vec![fill; w * h] }
    }
    fn paste(&mut self, other: &Image, x: usize, y: usize) {
        for row in 0..other.h.min(self.h.saturating_sub(y)) {
            let n = other.w.min(self.w.saturating_sub(x));
            let (to, from) = ((y + row) * self.w + x, row * other.w);
            self.pixels[to..to + n].copy_from_slice(&other.pixels[from..from + n]);
        }
    }
}

struct Lettering {
    font: Font,
    size: f32,
}
impl Lettering {
    fn load(file: &str, size: f32) -> Result<Lettering> {
        let path = std::path::Path::new(&std::env::var("WINDIR")?).join("Fonts").join(file);
        let bytes = std::fs::read(&path).with_context(|| format!("no font {file}"))?;
        let settings = FontSettings { scale: size, ..Default::default() };
        Ok(Lettering { font: Font::from_bytes(bytes, settings).map_err(anyhow::Error::msg)?, size })
    }
    fn width(&self, text: &str) -> f32 {
        text.chars().map(|c| self.font.metrics(c, self.size).advance_width).sum()
    }
    /// Draw with the top of the line at `y`.
    fn draw(&self, im: &mut Image, x: f32, y: f32, text: &str, colour: Colour) {
        let base = y + self.font.horizontal_line_metrics(self.size).map_or(self.size, |m| m.ascent);
        let mut x = x;
        for c in text.chars() {
            let (m, cover) = self.font.rasterize(c, self.size);
            let (left, top) = ((x + m.xmin as f32).round() as i32, base.round() as i32 - m.ymin - m.height as i32);
            for (i, &a) in cover.iter().enumerate() {
                let (px, py) = (left + (i % m.width) as i32, top + (i / m.width) as i32);
                if a > 0 && px >= 0 && py >= 0 && (px as usize) < im.w && (py as usize) < im.h {
                    let (p, a) = (&mut im.pixels[py as usize * im.w + px as usize], a as f32 / 255.0);
                    for k in 0..3 {
                        p[k] += (colour[k] - p[k]) * a;
                    }
                    p[3] += (1.0 - p[3]) * a;
                }
            }
            x += m.advance_width;
        }
    }
}

pub struct Painter {
    scale: f32,
    on_left: bool,
    px: usize,
    small: Lettering,
    big: Lettering,
    // these move gently towards what the state asks for
    size: f32,
    loud: f32,
    one: Colour,
    two: Colour,
    panel: Option<((State, String, bool, &'static str), Option<Image>)>,
}
fn ease(from: &mut Colour, to: Colour, by: f32) {
    for k in 0..3 {
        from[k] += (to[k] - from[k]) * by;
    }
}

impl Painter {
    pub fn new(scale: f32, on_left: bool) -> Result<Painter> {
        let look = State::Asleep.look();
        Ok(Painter {
            scale,
            on_left,
            px: (ORB * scale).round() as usize,
            small: Lettering::load("seguisb.ttf", 12.0 * scale)?,
            big: Lettering::load("segoeui.ttf", 15.5 * scale)?,
            size: 0.58,
            loud: 0.0,
            one: look.one,
            two: look.two,
            panel: None,
        })
    }

    fn orb(&mut self, v: &View, t: f32, by: f32, pointed: bool) -> Image {
        let look = v.state.look();
        self.size += (look.size - self.size) * by;
        ease(&mut self.one, look.one, by);
        ease(&mut self.two, look.two, by);
        self.loud += ((v.level as f32 * 9.0).min(1.0).powf(0.6) - self.loud) * 0.45;
        let speed = match v.state {
            State::Thinking | State::Working => 2.6,
            State::Hearing => 1.5,
            State::Speaking => 1.6,
            _ => 0.6,
        };
        let still = v.state.still();
        let wave = if still { 0.0 } else { 0.020 + 0.040 * self.loud + if speed > 2.0 { 0.022 } else { 0.0 } };
        let (s, size, half) = (t * speed, self.size, self.px as f32 / 2.0);
        let soft = 1.1 / half;
        let base = 0.74 * size * (1.0 + 0.10 * self.loud + 0.02 * (t * 2.0).sin());
        let (turn_x, turn_y) = ((s * 0.7).cos(), (s * 0.7).sin());
        let ring_on = v.state == State::Listening && v.left < 1.0;
        let sign_on = pointed || v.state == State::Off; // a power sign: this is a switch
        let badge: Option<Colour> = match v.sight {
            Sight::Off => None,
            Sight::Looking => Some([236.0, 236.0, 240.0]),
            Sight::Following => Some([70.0, 220.0, 120.0]),
            Sight::Fist => Some([255.0, 196.0, 40.0]),
        };
        let (thick, big) = (1.6 * self.scale / half, 0.30 * size);
        let line = |away: f32| ((thick - away) / soft + 0.5).clamp(0.0, 1.0);

        let mut im = Image::new(self.px, self.px, [0.0; 4]);
        let c = (self.px - 1) as f32 / 2.0;
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let (x, y) = (((i % self.px) as f32 - c) / c, ((i / self.px) as f32 - c) / c);
            let (r, a) = (x.hypot(y), y.atan2(x));
            let ripple = (3.0 * a + s * 1.7).sin() + 0.6 * (5.0 * a - s * 2.3).sin() + 0.5 * (2.0 * a + s).sin();
            let edge = base * (1.0 + wave * ripple);
            let body = ((edge - r) / soft + 0.5).clamp(0.0, 1.0);
            let swirl = 0.5
                + 0.5 * (2.6 * x / size * turn_x + 2.6 * y / size * turn_y + 1.4 * (2.2 * y / size + s).sin()).sin();
            let shine = 0.55
                * (-((x + 0.26 * size).powi(2) + (y + 0.32 * size).powi(2)) / (0.07 * size * size)).exp();
            let glow = 0.42 * (-(r - edge).max(0.0) / (0.10 * size)).exp() * ((1.0 - r) / 0.12).clamp(0.0, 1.0);
            let mut alpha = body * if still { 0.90 } else { 0.97 } + (1.0 - body) * glow;
            let mut colour = [0, 1, 2].map(|k| {
                let mixed = self.one[k] * swirl + self.two[k] * (1.0 - swirl);
                mixed + (255.0 - mixed) * shine
            });
            if ring_on {
                // the ring runs out when the conversation does
                let turn = (a + PI / 2.0).rem_euclid(TAU) / TAU;
                let strength = if turn < v.left as f32 { 0.95 } else { 0.15 };
                let ring = (1.5 - (r - 0.70).abs() * half / self.scale).clamp(0.0, 1.0) * strength;
                if ring > alpha {
                    (colour, alpha) = (self.one, ring);
                }
            }
            if sign_on {
                let gap = x.abs() < 0.45 * big && y < 0.0;
                let circle = if gap { 0.0 } else { line((r - big).abs()) };
                let bar = line(x.hypot(((y + 0.75 * big).abs() - 0.5 * big).max(0.0)));
                let sign = circle.max(bar);
                colour = colour.map(|v| v * (1.0 - sign) + 255.0 * sign);
            }
            if let Some(badge) = badge {
                let away = (x - 0.46).hypot(y - 0.46);
                let cover = |r: f32| ((r - away) / soft + 0.5).clamp(0.0, 1.0);
                let (rim, inner) = (cover(0.17), cover(0.12));
                colour = [0, 1, 2].map(|k| {
                    let c = colour[k] + ([22.0, 23.0, 28.0][k] - colour[k]) * rim;
                    c + (badge[k] - c) * inner
                });
                alpha = alpha.max(rim);
            }
            *p = [colour[0], colour[1], colour[2], alpha];
        }
        im
    }

    /// The label and the newest words, on a dark panel.
    fn words(&mut self, v: &View, pointed: bool) -> Option<Image> {
        let key = (v.state, v.text.clone(), pointed, v.note);
        if self.panel.as_ref().is_none_or(|(k, _)| *k != key) {
            self.panel = Some((key, self.draw_words(v, pointed)));
        }
        self.panel.as_ref().and_then(|(_, p)| p.clone())
    }
    fn draw_words(&self, v: &View, pointed: bool) -> Option<Image> {
        let (look, s) = (v.state.look(), self.scale);
        let label = match (pointed, v.state) {
            _ if !v.note.is_empty() => v.note,
            (false, _) => look.label,
            (true, State::Asleep) => "Say \"Hamza\", or click for options",
            (true, _) => "Click for options",
        };
        if label.is_empty() {
            return None;
        }
        let (pad, room) = (12.0 * s, (WIDTH - ORB - GAP - 24.0) * s);
        let lines = self.wrap(&v.text, room);
        let widest = lines.iter().map(|l| self.big.width(l)).fold(self.small.width(label), f32::max);
        let w = (widest.min(room) + 2.0 * pad).ceil() as usize;
        let h = ((18.0 + 22.0 * lines.len() as f32) * s + 1.5 * pad).ceil() as usize;
        let mut im = Image::new(w, h, [22.0, 23.0, 28.0, 0.0]);
        let (corner, middle) = (12.0 * s, (w as f32 / 2.0, h as f32 / 2.0));
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let x = ((i % w) as f32 + 0.5 - middle.0).abs() - middle.0 + corner;
            let y = ((i / w) as f32 + 0.5 - middle.1).abs() - middle.1 + corner;
            let outside = x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - corner;
            p[3] = (0.5 - outside).clamp(0.0, 1.0) * 232.0 / 255.0;
        }
        self.small.draw(&mut im, pad, pad * 0.7, label, look.one);
        for (i, line) in lines.iter().enumerate() {
            self.big.draw(&mut im, pad, pad * 0.7 + (18.0 + 22.0 * i as f32) * s, line, [244.0, 244.0, 247.0]);
        }
        Some(im)
    }
    /// The last three lines of the text.
    fn wrap(&self, text: &str, room: f32) -> Vec<String> {
        let mut lines: Vec<String> = vec![];
        for word in text.split_whitespace() {
            match lines.last_mut() {
                Some(l) if self.big.width(&format!("{l} {word}")) <= room => *l = format!("{l} {word}"),
                _ => lines.push(word.into()),
            }
        }
        if lines.len() > 3 {
            lines.drain(..lines.len() - 3);
            let mut words: Vec<&str> = lines[0].split(' ').collect();
            while words.len() > 1 && self.big.width(&format!("… {}", words.join(" "))) > room {
                words.remove(0);
            }
            lines[0] = format!("… {}", words.join(" "));
        }
        lines
    }

    pub fn frame(&mut self, v: &View, t: f32, pointed: bool) -> Image {
        let size = |n: f32| (n * self.scale).round() as usize;
        let (gap, mut im) = (size(GAP), Image::new(size(WIDTH), size(HEIGHT), [0.0; 4]));
        let orb = self.orb(v, t, 0.16, pointed);
        im.paste(&orb, if self.on_left { 0 } else { im.w - self.px }, (im.h - self.px) / 2);
        if let Some(p) = self.words(v, pointed) {
            let x = if self.on_left { self.px + gap } else { (im.w - self.px - gap).saturating_sub(p.w) };
            im.paste(&p, x, im.h.saturating_sub(p.h) / 2);
        }
        im
    }
    fn settled(&self, state: State) -> bool {
        let look = state.look();
        (self.size - look.size).abs() < 0.005 && (0..3).all(|k| (self.one[k] - look.one[k]).abs() < 2.0)
    }
}

// ---- the window ----
static CLICKED: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

unsafe extern "system" fn on_message(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONUP => {
            if let Some(f) = CLICKED.get() {
                f();
            }
            LRESULT(0)
        }
        // a click must not take the keyboard away from what the user is typing in
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

/// Pixels that Windows can show.
struct Surface {
    dc: HDC,
    pixels: *mut [u8; 4],
    w: usize,
    h: usize,
}
impl Surface {
    fn new(w: usize, h: usize) -> Result<Surface> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut head = BITMAPINFO::default();
            head.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            };
            let mut pixels = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &head, DIB_RGB_COLORS, &mut pixels, None, 0)?;
            SelectObject(dc, bitmap.into());
            Ok(Surface { dc, pixels: pixels.cast(), w, h })
        }
    }
    fn pixels(&mut self) -> &mut [[u8; 4]] {
        unsafe { std::slice::from_raw_parts_mut(self.pixels, self.w * self.h) }
    }
    fn show(&self, window: HWND) {
        let (size, from) = (SIZE { cx: self.w as i32, cy: self.h as i32 }, POINT::default());
        let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        unsafe {
            let _ = UpdateLayeredWindow(
                window, None, None, Some(&size), Some(self.dc), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA,
            );
        }
    }
}

/// A see-through window that stays on top, drawn with real transparency. Clicks pass through it, except on the orb:
/// that is covered by a second, invisible window which takes them.
struct Window {
    place: String,
    scale: f32,
    picture: HWND,
    button: HWND,
    surface: Surface,
    px: i32,
    /// Where the orb is within the picture, and on the screen.
    orb: (i32, i32),
    corner: (i32, i32),
    /// How far from its centre the orb takes clicks.
    reach: f32,
}
impl Window {
    fn new(place: &str) -> Result<Window> {
        unsafe {
            let scale = GetDpiForSystem() as f32 / 96.0;
            let size = |n: f32| (n * scale).round() as i32;
            let (w, h, px) = (size(WIDTH), size(HEIGHT), size(ORB));
            let class = WNDCLASSW {
                lpfnWndProc: Some(on_message),
                hInstance: GetModuleHandleW(None)?.into(),
                hCursor: LoadCursorW(None, IDC_HAND)?,
                lpszClassName: w!("HamzaOrb"),
                ..Default::default()
            };
            RegisterClassW(&class);
            // layered, on top, not in the taskbar or Alt+Tab, never active; untitled, so no tool lists it
            let style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let make = |extra, w, h| -> Result<HWND> {
                let window = CreateWindowExW(
                    style | extra, w!("HamzaOrb"), w!(""), WS_POPUP, 0, 0, w, h, None, None, Some(class.hInstance), None,
                )?;
                // Hamza looks at the screen; the orb is not part of it
                let _ = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
                Ok(window)
            };
            let (picture, button) = (make(WS_EX_TRANSPARENT, w, h)?, make(WINDOW_EX_STYLE(0), px, px)?);
            let reach = 0.62 * px as f32 / 2.0;
            let mut cover = Surface::new(px as usize, px as usize)?;
            let c = (px - 1) as f32 / 2.0;
            for (i, p) in cover.pixels().iter_mut().enumerate() {
                let i = i as i32;
                // the faintest there is: cannot be seen, but takes clicks
                p[3] = (((i % px) as f32 - c).hypot((i / px) as f32 - c) <= reach) as u8;
            }
            cover.show(button);
            let mut me = Window {
                place: place.into(),
                scale,
                picture,
                button,
                surface: Surface::new(w as usize, h as usize)?,
                px,
                orb: (if place.contains("left") { 0 } else { w - px }, (h - px) / 2),
                corner: (0, 0),
                reach,
            };
            me.keep_on_top();
            Ok(me)
        }
    }
    fn set_visible(&self, yes: bool) {
        for w in [self.picture, self.button] {
            unsafe {
                let _ = ShowWindow(w, if yes { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }
    fn keep_on_top(&mut self) {
        unsafe {
            let mut area = RECT::default(); // the screen without the taskbar
            let to = Some(&mut area as *mut RECT as *mut _);
            if SystemParametersInfoW(SPI_GETWORKAREA, 0, to, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_err() {
                return;
            }
            let (m, w, h) = ((8.0 * self.scale).round() as i32, self.surface.w as i32, self.surface.h as i32);
            let x = if self.place.contains("left") {
                area.left + m
            } else if self.place.contains("right") {
                area.right - w - m
            } else {
                (area.left + area.right - w) / 2
            };
            let y = if self.place.contains("top") { area.top + m } else { area.bottom - h - m };
            self.corner = (x + self.orb.0, y + self.orb.1);
            for (window, (x, y)) in [(self.picture, (x, y)), (self.button, self.corner)] {
                let _ = SetWindowPos(window, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
    fn pointed_at(&self) -> bool {
        let mut p = POINT::default();
        let half = self.px as f32 / 2.0;
        unsafe { GetCursorPos(&mut p) }.is_ok()
            && ((p.x - self.corner.0) as f32 - half).hypot((p.y - self.corner.1) as f32 - half) <= self.reach
    }
    fn draw(&mut self, im: &Image) {
        for (to, p) in self.surface.pixels().iter_mut().zip(&im.pixels) {
            // Windows wants the colours already multiplied
            let c = |v: f32| (v.clamp(0.0, 255.0) * p[3]) as u8;
            *to = [c(p[2]), c(p[1]), c(p[0]), (p[3] * 255.0) as u8];
        }
        self.surface.show(self.picture);
    }
    /// Handle clicks, waiting up to this long for one.
    fn pump(&self, wait: Duration) {
        unsafe {
            MsgWaitForMultipleObjects(None, false, wait.as_millis() as u32, QS_ALLINPUT);
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
    }
}

/// Draw the orb for as long as the program runs. `view` gives what to show, or None to hide it.
pub fn run(place: &str, view: impl Fn() -> Option<View>, clicked: impl Fn() + Send + Sync + 'static) -> Result<()> {
    if CLICKED.set(Box::new(clicked)).is_err() {
        bail!("there is already an orb");
    }
    let mut window = Window::new(place)?;
    let mut painter = Painter::new(window.scale, place.contains("left"))?;
    let (began, mut checked, mut visible) = (Instant::now(), Instant::now(), false);
    let mut drawn: Option<(View, bool)> = None;
    loop {
        let t = Instant::now();
        let v = view();
        if v.is_some() != visible {
            visible = v.is_some();
            window.set_visible(visible);
            drawn = None;
        }
        let Some(v) = v else {
            window.pump(Duration::from_millis(200));
            continue;
        };
        if checked.elapsed() > Duration::from_secs(2) {
            window.keep_on_top();
            checked = t;
        }
        let (pointed, settled, state) = (window.pointed_at(), painter.settled(v.state), v.state);
        let now = (v, pointed);
        if !(state.still() && settled && drawn.as_ref() == Some(&now)) {
            window.draw(&painter.frame(&now.0, began.elapsed().as_secs_f32(), pointed));
            drawn = Some(now);
        }
        let pause = if settled && (state.still() || state.calm()) { 83 } else { 41 };
        window.pump(Duration::from_millis(pause).saturating_sub(t.elapsed()).max(Duration::from_millis(5)));
    }
}
