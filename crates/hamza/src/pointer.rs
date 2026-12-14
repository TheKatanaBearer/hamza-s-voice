//! From hands to the mouse. An open hand moves the cursor; the right hand closing is the left button, held for as long as
//! the hand is closed, and the left hand closing is a right click. The right index finger alone scrolls. Nothing here touches Windows, so it can be tested.
use crate::hands::Hand;
use std::collections::VecDeque;

type Point = (f32, f32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Move(f32, f32),
    Press,
    Release,
    RightClick,
    /// Turn the wheel: 120 is one notch, and above zero is up.
    Scroll(i32),
}

/// All four fingers below this: a fist.
const FIST: f32 = 1.3;
/// Above this the fist has opened again.
const OPENED: f32 = 1.4;
/// Below this the hand may be about to close, so the cursor waits.
const CLOSING: f32 = 1.5;
/// A hand must be held open this long before it does anything, so that a hand on a chin or around a cup does not.
const READY_AFTER: f64 = 0.25;
/// A hand may be missed in some pictures for this long.
const LOST_AFTER: f64 = 0.4;
/// The cursor goes back this much when a fist is made, because the hand moves a little as it begins to close.
const REWIND: f64 = 0.1;
/// How far a fist must move, in widths of the picture, to drag something along.
const DRAG: f32 = 0.045;
/// While a fist is still being made, the palm moves without the user meaning it.
const SETTLE: f64 = 0.2;
/// At normal speed the cursor crosses the screen while the hand crosses this much of the picture.
const REACH: f32 = 0.5;
/// Pointing: the index finger above the first, the other three below the second.
const POINTS: (f32, f32) = (1.5, 1.35);
/// Once it scrolls, a finger that bends a little still points.
const STILL_POINTS: (f32, f32) = (1.4, 1.45);
/// The finger must point this long before it scrolls: in a hand that closes, the index finger may be the last to bend.
const POINT_AFTER: f64 = 0.2;
/// The tip of a finger held still moves about this much, in heights of the picture.
const SLACK: f32 = 0.01;
/// How far the wheel turns while a slow finger crosses the height of the picture.
const WHEEL: f32 = 3600.0;
/// The wheel is turned at least this much at a time.
const TURN: f32 = 20.0;

/// Steadies a slow hand without making a quick one lag (the "one euro" filter).
#[derive(Default)]
struct Steady(Option<(Point, Point)>);
impl Steady {
    fn next(&mut self, p: Point, dt: f32) -> Point {
        let Some((at, speed)) = self.0 else {
            self.0 = Some((p, (0.0, 0.0)));
            return p;
        };
        let share = |cutoff: f32| 1.0 / (1.0 + 1.0 / (std::f32::consts::TAU * cutoff * dt));
        let toward = |a: Point, b: Point, by: f32| (a.0 + (b.0 - a.0) * by, a.1 + (b.1 - a.1) * by);
        let speed = toward(speed, ((p.0 - at.0) / dt, (p.1 - at.1) / dt), share(1.5));
        let at = toward(at, p, share(1.5 + 12.0 * speed.0.hypot(speed.1)));
        self.0 = Some((at, speed));
        at
    }
}

#[derive(Default)]
struct Side {
    steady: Steady,
    seen: f64,
    open_since: Option<f64>,
    ready: bool,
    fist: bool,
    /// When the fingers began to bend.
    closing_since: Option<f64>,
    /// After opening, the cursor waits until then.
    wait_until: f64,
    /// Where the fist was made, until it drags.
    made_at: Option<Point>,
    settled_at: f64,
    at: Point,
    target: Point,
    /// When the index finger was first seen alone.
    pointing_since: Option<f64>,
    scroll: Option<Scroll>,
    /// It has scrolled, and must open before it does anything else.
    scrolled: bool,
}

struct Scroll {
    steady: Steady,
    /// Where the finger is, give or take `SLACK`.
    tip: f32,
    /// What the wheel has yet to turn.
    owed: f32,
}

pub struct Pointer {
    screen: Point,
    /// Widths of the picture per height of the picture.
    shape: f32,
    speed: f32,
    cursor: Point,
    /// Where the cursor has been.
    path: VecDeque<(f64, Point)>,
    /// The right hand, the left hand.
    sides: [Side; 2],
    steering: Option<usize>,
    /// The user is moving the real mouse.
    mouse_until: f64,
    last: f64,
    pressed: bool,
}

impl Pointer {
    /// For a screen and a picture of these sizes, with the cursor here.
    pub fn new(screen: Point, picture: Point, speed: f32, cursor: Point) -> Pointer {
        Pointer {
            screen,
            shape: picture.0 / picture.1,
            speed: speed.clamp(0.2, 5.0),
            cursor,
            path: VecDeque::new(),
            sides: Default::default(),
            steering: None,
            mouse_until: 0.0,
            last: 0.0,
            pressed: false,
        }
    }
    /// Is a hand moving the cursor, or scrolling?
    pub fn following(&self) -> bool {
        self.steering.is_some() || self.sides[0].scroll.is_some()
    }
    pub fn fist(&self) -> bool {
        self.sides.iter().any(|s| s.ready && s.fist)
    }

    /// Where on the screen the hand points. Each hand has its own comfortable place in front of the camera.
    fn target(&self, side: usize, p: Point) -> Point {
        let middle = if side == 0 { 0.62 } else { 0.38 };
        let per_width = self.screen.0 * self.speed / REACH;
        ((p.0 - middle) * per_width + self.screen.0 / 2.0, (p.1 - 0.5) / self.shape * per_width + self.screen.1 / 2.0)
    }

    /// What to do with the mouse, given the hands in this picture and where the cursor really is.
    pub fn step(&mut self, hands: &[Hand], cursor: Point, t: f64) -> Vec<Act> {
        let dt = ((t - self.last) as f32).clamp(0.005, 0.2);
        self.last = t;
        let mut acts = vec![];
        if (cursor.0 - self.cursor.0).abs().max((cursor.1 - self.cursor.1).abs()) > 2.0 {
            self.cursor = cursor;
            self.path.clear();
            self.mouse_until = t + 0.3;
        }
        for n in 0..2 {
            // the surest way to tell two right hands apart: the more open one is meant
            let hand = hands.iter().filter(|h| h.right == (n == 0)).max_by(|a, b| a.open.total_cmp(&b.open));
            match hand {
                Some(h) => self.one(n, h, dt, t, &mut acts),
                None if t - self.sides[n].seen > LOST_AFTER => {
                    self.sides[n] = Side::default();
                    if n == 0 {
                        self.release(&mut acts);
                    }
                }
                None => {}
            }
        }
        // the right hand moves the cursor, or the left one when it is alone; what is being scrolled is under the cursor
        let steering = (0..2).find(|&n| self.sides[n].ready).filter(|_| !self.sides[0].scrolled);
        if self.steering != steering {
            self.steering = steering; // `one` keeps the target of both, so the cursor does not jump
            self.path.clear();
        }
        self.path.push_back((t, self.cursor));
        while self.path.front().is_some_and(|(at, _)| t - at > 1.5) {
            self.path.pop_front();
        }
        acts
    }

    fn one(&mut self, n: usize, h: &Hand, dt: f32, t: f64, acts: &mut Vec<Act>) {
        let side = &mut self.sides[n];
        side.seen = t;
        side.at = side.steady.next((h.x, h.y), dt);
        let at = side.at;
        let target = self.target(n, at);
        let side = &mut self.sides[n];
        let before = std::mem::replace(&mut side.target, target);

        if n == 0 && self.scroll(h, dt, t, acts) {
            return;
        }
        let side = &mut self.sides[n];
        if !side.ready {
            if h.open < CLOSING {
                side.open_since = None;
            } else if t - *side.open_since.get_or_insert(t) >= READY_AFTER {
                side.ready = true;
                side.scrolled = false;
            }
            return;
        }
        if h.open >= CLOSING {
            side.closing_since = None;
        } else {
            side.closing_since.get_or_insert(t);
        }
        if !side.fist && h.most() < FIST {
            side.fist = true;
            side.made_at = Some(at);
            side.settled_at = t + SETTLE;
            let aimed = side.closing_since.unwrap_or(t) - REWIND;
            if self.steering == Some(n) && t > self.mouse_until {
                if let Some(&(_, p)) = self.path.iter().rev().find(|(at, _)| *at <= aimed) {
                    self.go(p, acts);
                }
            }
            if n == 0 {
                self.pressed = true;
                acts.push(Act::Press);
            } else {
                acts.push(Act::RightClick);
            }
            return;
        }
        if side.fist && h.open > OPENED {
            side.fist = false;
            side.wait_until = t + 0.15;
            if n == 0 {
                self.release(acts);
            }
            return;
        }
        if side.made_at.is_some() && t < side.settled_at {
            side.made_at = Some(at);
        }
        if side.fist && side.made_at.is_some_and(|m| (m.0 - at.0).hypot((m.1 - at.1) / self.shape) > DRAG) {
            side.made_at = None;
        }
        let dragging = side.fist && n == 0 && side.made_at.is_none();
        let pointing = !side.fist && side.closing_since.is_none() && t > side.wait_until;
        if self.steering == Some(n) && t > self.mouse_until && (dragging || pointing) {
            self.travel(before, target, dt, acts);
        }
    }

    /// The wheel follows the tip of the right index finger: up is up. Bending the finger lets go, so that it can be
    /// brought back and scroll on. Is it scrolling?
    fn scroll(&mut self, h: &Hand, dt: f32, t: f64, acts: &mut Vec<Act>) -> bool {
        let side = &mut self.sides[0];
        let (index, others) = if side.scroll.is_some() { STILL_POINTS } else { POINTS };
        if h.index < index || h.others > others {
            side.pointing_since = None;
            side.scroll = None;
            return false;
        }
        if t - *side.pointing_since.get_or_insert(t) < POINT_AFTER {
            return false;
        }
        let s = side.scroll.get_or_insert_with(|| Scroll { steady: Steady::default(), tip: h.tip, owed: 0.0 });
        let tip = s.steady.next((0.0, h.tip), dt).1;
        let up = s.tip - tip;
        let up = up - up.clamp(-SLACK, SLACK);
        s.tip -= up;
        // a quick finger scrolls further, so that bringing it back slowly does not undo everything
        let quick = ((up.abs() / dt - 0.4) / 1.0).clamp(0.0, 1.0);
        s.owed += up * WHEEL * (1.0 + 2.0 * quick);
        if s.owed.abs() >= TURN {
            acts.push(Act::Scroll(s.owed as i32));
            s.owed = s.owed.fract();
        }
        // from here on a fist is a bent finger and not a click, until the hand has been open
        side.scrolled = true;
        side.ready = false;
        side.open_since = None;
        side.closing_since = None;
        side.fist = false;
        self.release(acts);
        true
    }

    /// A slow hand moves the cursor less, for aiming. What that leaves behind is made up in quick movements, so the
    /// cursor stays about where the hand is.
    fn travel(&mut self, from: Point, to: Point, dt: f32, acts: &mut Vec<Act>) {
        let d = (to.0 - from.0, to.1 - from.1);
        let long = d.0.hypot(d.1);
        let quick = ((long / dt / self.screen.1 - 0.1) / 0.6).clamp(0.0, 1.0);
        let gain = 0.4 + 0.6 * quick;
        let mut p = (self.cursor.0 + d.0 * gain, self.cursor.1 + d.1 * gain);
        let left = (to.0 - p.0, to.1 - p.1);
        let share = (0.8 * quick * long / left.0.hypot(left.1).max(1e-3)).min(1.0);
        p = (p.0 + left.0 * share, p.1 + left.1 * share);
        self.go(p, acts);
    }
    fn go(&mut self, p: Point, acts: &mut Vec<Act>) {
        self.cursor = (p.0.clamp(0.0, self.screen.0 - 1.0), p.1.clamp(0.0, self.screen.1 - 1.0));
        acts.push(Act::Move(self.cursor.0, self.cursor.1));
    }
    fn release(&mut self, acts: &mut Vec<Act>) {
        if std::mem::take(&mut self.pressed) {
            acts.push(Act::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hand with its fingers stretched alike.
    fn hand(right: bool, x: f32, y: f32, open: f32) -> Hand {
        Hand { right, x, y, open, index: open + 0.1, others: open, tip: y - 0.2 }
    }

    /// Plays hands at 30 pictures a second, and moves a made-up cursor.
    struct Desk {
        p: Pointer,
        t: f64,
        cursor: Point,
        acts: Vec<Act>,
    }
    impl Desk {
        fn new() -> Desk {
            let cursor = (640.0, 360.0);
            Desk { p: Pointer::new((1280.0, 720.0), (640.0, 480.0), 1.0, cursor), t: 1000.0, cursor, acts: vec![] }
        }
        fn show(&mut self, hands: &[Hand]) {
            self.t += 1.0 / 30.0;
            for a in self.p.step(hands, (self.cursor.0.round(), self.cursor.1.round()), self.t) {
                match a {
                    Act::Move(x, y) => self.cursor = (x, y),
                    a => self.acts.push(a),
                }
            }
        }
        /// A hand going from one place to another.
        fn hand(&mut self, right: bool, open: f32, from: Point, to: Point, pictures: usize) {
            for k in 1..=pictures {
                let by = k as f32 / pictures as f32;
                let (x, y) = (from.0 + (to.0 - from.0) * by, from.1 + (to.1 - from.1) * by);
                self.show(&[hand(right, x, y, open)]);
            }
        }
        fn still(&mut self, right: bool, open: f32, at: Point, pictures: usize) {
            self.hand(right, open, at, at, pictures);
        }
        /// The index finger alone, its tip going up or down.
        fn point(&mut self, right: bool, from: f32, to: f32, pictures: usize) {
            for k in 1..=pictures {
                let tip = from + (to - from) * k as f32 / pictures as f32;
                self.show(&[Hand { right, x: 0.62, y: tip + 0.2, open: 1.05, index: 1.8, others: 1.0, tip }]);
            }
        }
        fn turned(&self) -> i32 {
            self.acts.iter().map(|a| if let Act::Scroll(by) = a { *by } else { 0 }).sum()
        }
        fn nothing(&mut self, pictures: usize) {
            (0..pictures).for_each(|_| self.show(&[]));
        }
    }
    const MIDDLE: Point = (0.62, 0.5);

    #[test]
    fn a_right_fist_is_a_left_click_where_the_cursor_was() {
        let mut d = Desk::new();
        d.still(true, 1.75, MIDDLE, 15);
        d.hand(true, 1.75, MIDDLE, (0.75, 0.4), 10);
        d.still(true, 1.75, (0.75, 0.4), 15);
        let aimed = d.cursor;
        assert!(aimed.0 > 850.0 && aimed.1 < 320.0, "{aimed:?}");
        // closing drags the palm down a little
        d.still(true, 1.4, (0.752, 0.41), 1);
        d.still(true, 0.8, (0.755, 0.42), 6);
        assert_eq!(d.acts, [Act::Press]);
        d.still(true, 1.75, (0.75, 0.4), 10);
        assert_eq!(d.acts, [Act::Press, Act::Release]);
        assert!((d.cursor.0 - aimed.0).abs() < 4.0 && (d.cursor.1 - aimed.1).abs() < 4.0, "{aimed:?} {:?}", d.cursor);
    }
    #[test]
    fn a_left_fist_is_one_right_click() {
        let mut d = Desk::new();
        d.still(false, 1.75, (0.38, 0.5), 15);
        d.still(false, 0.8, (0.38, 0.5), 30);
        d.still(false, 1.75, (0.38, 0.5), 10);
        assert_eq!(d.acts, [Act::RightClick]);
    }
    #[test]
    fn a_left_fist_clicks_where_the_right_hand_points() {
        let mut d = Desk::new();
        let both = |d: &mut Desk, open: f32, n: usize| {
            let right = hand(true, 0.7, 0.5, 1.75);
            (0..n).for_each(|_| d.show(&[hand(false, 0.3, 0.6, open), right]));
        };
        both(&mut d, 1.75, 20);
        let aimed = d.cursor;
        both(&mut d, 0.8, 10);
        assert_eq!((d.acts.as_slice(), d.cursor), ([Act::RightClick].as_slice(), aimed));
    }
    #[test]
    fn a_moving_fist_drags_and_losing_the_hand_lets_go() {
        let mut d = Desk::new();
        d.still(true, 1.75, MIDDLE, 15);
        d.still(true, 0.8, MIDDLE, 5);
        let from = d.cursor;
        d.hand(true, 0.8, MIDDLE, (0.8, 0.5), 15);
        assert!(d.cursor.0 > from.0 + 200.0, "{from:?} {:?}", d.cursor);
        assert_eq!(d.acts, [Act::Press]);
        d.nothing(5);
        assert_eq!(d.acts, [Act::Press], "missed in a few pictures only");
        d.nothing(15);
        assert_eq!(d.acts, [Act::Press, Act::Release]);
    }
    #[test]
    fn a_hand_that_was_never_open_does_nothing() {
        let mut d = Desk::new();
        d.hand(true, 0.9, MIDDLE, (0.8, 0.3), 60);
        d.still(true, 1.75, (0.8, 0.3), 4);
        d.still(true, 0.9, (0.8, 0.3), 30);
        assert_eq!((d.acts.len(), d.cursor), (0, (640.0, 360.0)));
    }
    #[test]
    fn pointing_is_not_a_fist() {
        let mut d = Desk::new();
        d.still(true, 1.75, MIDDLE, 15);
        d.point(true, 0.3, 0.3, 30);
        assert!(d.acts.is_empty());
    }
    #[test]
    fn a_pointing_finger_scrolls_and_leaves_the_cursor_alone() {
        for opened_first in [true, false] {
            let mut d = Desk::new();
            if opened_first {
                d.still(true, 1.75, MIDDLE, 15);
            }
            let cursor = d.cursor;
            d.point(true, 0.5, 0.5, 10);
            assert_eq!(d.turned(), 0);
            d.point(true, 0.5, 0.3, 30);
            let up = d.turned();
            assert!((500..1000).contains(&up), "{up}");
            d.point(true, 0.3, 0.5, 30);
            assert!(d.turned().abs() < 150, "{}", d.turned());
            d.point(true, 0.5, 0.7, 30);
            assert!(d.turned() < -500, "{}", d.turned());
            assert_eq!(d.cursor, cursor);
            assert!(d.p.following());
        }
    }
    #[test]
    fn a_trembling_finger_does_not_scroll() {
        let mut d = Desk::new();
        for k in 0..60 {
            let y = 0.4 + if k % 2 == 0 { 0.006 } else { -0.006 };
            d.point(true, y, y, 1);
        }
        assert!(d.acts.is_empty(), "{:?}", d.acts);
    }
    #[test]
    fn bending_the_finger_lets_go_without_a_click() {
        let mut d = Desk::new();
        d.still(true, 1.75, MIDDLE, 15);
        d.point(true, 0.5, 0.5, 10);
        d.point(true, 0.5, 0.3, 15);
        let up = d.turned();
        d.hand(true, 0.8, MIDDLE, (0.62, 0.7), 15);
        assert_eq!(d.turned(), up);
        d.point(true, 0.5, 0.5, 10);
        d.point(true, 0.5, 0.3, 15);
        assert!(d.turned() > up + 400);
        assert!(d.acts.iter().all(|a| matches!(a, Act::Scroll(_))), "{:?}", d.acts);
        // an open hand has the mouse back
        d.acts.clear();
        d.still(true, 1.75, MIDDLE, 15);
        d.still(true, 0.8, MIDDLE, 5);
        assert_eq!(d.acts, [Act::Press]);
    }
    #[test]
    fn pointing_out_of_a_fist_lets_go_of_the_button() {
        let mut d = Desk::new();
        d.still(true, 1.75, MIDDLE, 15);
        d.still(true, 0.8, MIDDLE, 5);
        d.point(true, 0.5, 0.5, 15);
        assert_eq!(d.acts, [Act::Press, Act::Release]);
    }
    #[test]
    fn the_left_index_finger_does_not_scroll() {
        let mut d = Desk::new();
        d.point(false, 0.6, 0.3, 30);
        assert!(d.acts.is_empty());
    }
    #[test]
    fn a_new_hand_does_not_make_the_cursor_jump_and_the_corners_can_be_reached() {
        let mut d = Desk::new();
        d.still(true, 1.75, (0.9, 0.2), 30);
        assert_eq!(d.cursor, (640.0, 360.0));
        d.hand(true, 1.75, (0.9, 0.2), (0.3, 0.8), 15);
        for corner in [(0.95, 0.12), (0.28, 0.12), (0.28, 0.88), (0.95, 0.88)] {
            d.hand(true, 1.75, d.p.sides[0].at, corner, 15);
            d.still(true, 1.75, corner, 10);
            let edge = (if corner.0 > 0.5 { 1279.0 } else { 0.0 }, if corner.1 > 0.5 { 719.0 } else { 0.0 });
            assert_eq!(d.cursor, edge);
        }
    }
    #[test]
    fn the_real_mouse_wins() {
        let mut d = Desk::new();
        d.still(true, 1.75, MIDDLE, 15);
        d.cursor = (100.0, 100.0);
        d.still(true, 1.75, MIDDLE, 15);
        assert_eq!(d.cursor, (100.0, 100.0));
        d.hand(true, 1.75, MIDDLE, (0.63, 0.5), 10);
        assert!(d.cursor.0 < 200.0, "{:?}", d.cursor);
    }
    #[test]
    fn two_quick_fists_are_two_clicks_in_one_place() {
        let mut d = Desk::new();
        d.still(true, 1.75, MIDDLE, 15);
        for _ in 0..2 {
            d.still(true, 0.8, MIDDLE, 4);
            d.still(true, 1.75, MIDDLE, 4);
        }
        assert_eq!(d.acts, [Act::Press, Act::Release, Act::Press, Act::Release]);
        assert!((d.cursor.0 - 640.0).abs() <= 2.0);
    }
}
