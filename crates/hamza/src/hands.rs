//! Finding hands in a picture, with Google's MediaPipe models: one finds palms anywhere in the picture, the other finds
//! the 21 joints of one hand. Once a hand is found it is followed from its joints, which is quicker and steadier.
use crate::camera::Frame;
use crate::tts::load_model;
use anyhow::Result;
use common::models;
use ort::session::Session;
use ort::value::Tensor;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

pub const PALM_MODEL: &str = "hands/palm_detection_mediapipe_2023feb.onnx";
pub const HAND_MODEL: &str = "hands/handpose_estimation_mediapipe_2023feb.onnx";
const PALM_SIZE: usize = 192;
const HAND_SIZE: usize = 224;
const MOST: usize = 2;

/// A hand in the mirrored picture.
#[derive(Clone, Copy, Debug)]
pub struct Hand {
    pub right: bool,
    /// The middle of the palm, from 0 to 1 across and down the picture.
    pub x: f32,
    pub y: f32,
    /// How far the four fingers are stretched on average: about 0.8 in a fist, 1.75 in an open hand.
    pub open: f32,
    /// The same for the index finger alone.
    pub index: f32,
    /// The same for the one of the other three that is stretched the most.
    pub others: f32,
    /// How far down the picture the tip of the index finger is, from 0 to 1.
    pub tip: f32,
}
impl Hand {
    /// The finger that is stretched the most, so that pointing is not taken for a fist.
    pub fn most(&self) -> f32 {
        self.index.max(self.others)
    }
}

/// A turned square in the picture, in pixels. At angle 0 the fingers point up.
#[derive(Clone, Copy, Debug)]
struct Square {
    x: f32,
    y: f32,
    size: f32,
    angle: f32,
}
impl Square {
    /// From a place in the square, 0 to 1 both ways, to the picture.
    fn out(&self, u: f32, v: f32) -> (f32, f32) {
        let (a, b) = ((u - 0.5) * self.size, (v - 0.5) * self.size);
        let (sin, cos) = self.angle.sin_cos();
        (self.x + a * cos - b * sin, self.y + a * sin + b * cos)
    }
    /// The picture inside the square, `n` by `n`, as the models want it.
    fn cut(&self, f: &Frame, n: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(n * n * 3);
        let ((x0, y0), (x1, y1), (x2, y2)) = (self.out(0.0, 0.0), self.out(1.0, 0.0), self.out(0.0, 1.0));
        let step = 1.0 / n as f32;
        for row in 0..n {
            for column in 0..n {
                let (u, v) = ((column as f32 + 0.5) * step, (row as f32 + 0.5) * step);
                let x = x0 + (x1 - x0) * u + (x2 - x0) * v - 0.5;
                let y = y0 + (y1 - y0) * u + (y2 - y0) * v - 0.5;
                let (left, top) = (x.floor(), y.floor());
                let (dx, dy) = (x - left, y - top);
                let at = |i: i32, j: i32| {
                    let inside = i >= 0 && j >= 0 && (i as usize) < f.w && (j as usize) < f.h;
                    if inside { f.pixels[j as usize * f.w + i as usize] } else { [0; 4] }
                };
                let (i, j) = (left as i32, top as i32);
                let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i, j + 1), at(i + 1, j + 1));
                for k in [2, 1, 0] {
                    let upper = a[k] as f32 * (1.0 - dx) + b[k] as f32 * dx;
                    let lower = c[k] as f32 * (1.0 - dx) + d[k] as f32 * dx;
                    out.push((upper * (1.0 - dy) + lower * dy) / 255.0);
                }
            }
        }
        out
    }
}
/// How far a hand pointing this way is turned from pointing up.
fn turned(from: (f32, f32), to: (f32, f32)) -> f32 {
    let a = FRAC_PI_2 - (from.1 - to.1).atan2(to.0 - from.0);
    (a + PI).rem_euclid(TAU) - PI
}

struct Followed {
    square: Square,
    /// 1 = surely a right hand, 0 = surely a left one.
    right: f32,
    hand: Hand,
}
struct Joints {
    square: Square,
    sure: f32,
    right: f32,
    middle: (f32, f32),
    open: f32,
    index: f32,
    others: f32,
    tip: f32,
}

pub struct Finder {
    palms: Session,
    joints: Session,
    anchors: Vec<(f32, f32)>,
    followed: Vec<Followed>,
    pictures: usize,
}

impl Finder {
    pub fn new() -> Result<Finder> {
        // the places the palm model looks at: two per cell of a fine grid, six per cell of a coarse one
        let mut anchors = vec![];
        for (cells, each) in [(24, 2), (12, 6)] {
            for i in 0..cells * cells {
                let at = |n: usize| (n as f32 + 0.5) / cells as f32;
                anchors.extend(std::iter::repeat_n((at(i % cells), at(i / cells)), each));
            }
        }
        Ok(Finder {
            palms: load_model(&models().join(PALM_MODEL), 2)?,
            joints: load_model(&models().join(HAND_MODEL), 2)?,
            anchors,
            followed: vec![],
            pictures: 0,
        })
    }

    /// The hands in the next picture.
    pub fn look(&mut self, f: &Frame) -> Result<Vec<Hand>> {
        self.pictures += 1;
        let mut before = std::mem::take(&mut self.followed);
        for mut one in before.drain(..) {
            let j = self.find_joints(f, &one.square)?;
            if j.sure > 0.5 {
                // a fist says little about which hand it is, so only an open hand counts
                if j.open > 1.5 {
                    one.right += (j.right - one.right) * 0.2;
                }
                self.follow(f, j, one.right);
            }
        }
        // looking for new hands is the slow part, so not in every picture
        let every = if self.followed.is_empty() { 2 } else { 6 };
        if self.followed.len() < MOST && self.pictures % every == 0 {
            for palm in self.find_palms(f)? {
                let known = self.followed.iter().any(|o| (o.square.x - palm.x).hypot(o.square.y - palm.y) < 0.35 * o.square.size);
                if !known && self.followed.len() < MOST {
                    let first = self.find_joints(f, &palm)?;
                    if first.sure > 0.6 {
                        let j = self.find_joints(f, &first.square)?; // again, now that it is well framed
                        if j.sure > 0.6 {
                            let right = j.right;
                            self.follow(f, j, right);
                        }
                    }
                }
            }
        }
        Ok(self.followed.iter().map(|o| o.hand).collect())
    }
    fn follow(&mut self, f: &Frame, j: Joints, right: f32) {
        let same = |o: &Followed| (o.square.x - j.square.x).hypot(o.square.y - j.square.y) < 0.25 * o.square.size;
        if self.followed.iter().any(same) {
            return; // both drifted onto one hand
        }
        let hand = Hand {
            right: right > 0.5,
            x: j.middle.0 / f.w as f32,
            y: j.middle.1 / f.h as f32,
            open: j.open,
            index: j.index,
            others: j.others,
            tip: j.tip / f.h as f32,
        };
        self.followed.push(Followed { square: j.square, right, hand });
    }

    /// Squares around the palms in the whole picture, the surest first.
    fn find_palms(&mut self, f: &Frame) -> Result<Vec<Square>> {
        let whole = Square { x: f.w as f32 / 2.0, y: f.h as f32 / 2.0, size: f.w.max(f.h) as f32, angle: 0.0 };
        let input = Tensor::from_array(([1, PALM_SIZE, PALM_SIZE, 3], whole.cut(f, PALM_SIZE)))?;
        let out = self.palms.run(ort::inputs!["input_1" => input])?;
        let boxes = out["Identity"].try_extract_tensor::<f32>()?.1;
        let scores = out["Identity_1"].try_extract_tensor::<f32>()?.1;
        let mut found: Vec<(f32, [f32; 4], Square)> = vec![];
        for (i, &(ax, ay)) in self.anchors.iter().enumerate() {
            if scores[i] < 0.0 {
                continue; // less than 50% sure
            }
            let n = |k: usize| boxes[i * 18 + k] / PALM_SIZE as f32;
            let (x, y, w, h) = (n(0) + ax, n(1) + ay, n(2), n(3));
            let point = |k: usize| whole.out(n(4 + 2 * k) + ax, n(5 + 2 * k) + ay);
            let angle = turned(point(0), point(2)); // from the wrist to the middle finger
            let (cx, cy) = whole.out(x, y);
            let side = w.max(h) * whole.size;
            // the fingers are above the palm
            let (cx, cy) = (cx + 0.5 * side * angle.sin(), cy - 0.5 * side * angle.cos());
            found.push((scores[i], [x - w / 2.0, y - h / 2.0, x + w / 2.0, y + h / 2.0], Square { x: cx, y: cy, size: 2.6 * side, angle }));
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut kept: Vec<([f32; 4], Square)> = vec![];
        for (_, b, s) in found {
            let overlaps = |a: &[f32; 4]| {
                let both = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0) * (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
                let area = |r: &[f32; 4]| (r[2] - r[0]) * (r[3] - r[1]);
                both > 0.3 * (area(a) + area(&b) - both)
            };
            if !kept.iter().any(|(a, _)| overlaps(a)) {
                kept.push((b, s));
            }
        }
        Ok(kept.into_iter().take(2 * MOST).map(|(_, s)| s).collect())
    }

    /// The joints of the hand in this square, and the square to look at in the next picture.
    fn find_joints(&mut self, f: &Frame, s: &Square) -> Result<Joints> {
        let input = Tensor::from_array(([1, HAND_SIZE, HAND_SIZE, 3], s.cut(f, HAND_SIZE)))?;
        let out = self.joints.run(ort::inputs!["input_1" => input])?;
        let flat = out["Identity"].try_extract_tensor::<f32>()?.1;
        let sure = out["Identity_1"].try_extract_tensor::<f32>()?.1[0];
        // the model says which hand it looks like, and in a mirror a right hand looks like a left one
        let right = 1.0 - out["Identity_2"].try_extract_tensor::<f32>()?.1[0];
        // the same joints in metres, whichever way the hand is turned
        let real = out["Identity_3"].try_extract_tensor::<f32>()?.1;
        let p: Vec<(f32, f32)> =
            (0..21).map(|i| s.out(flat[i * 3] / HAND_SIZE as f32, flat[i * 3 + 1] / HAND_SIZE as f32)).collect();

        // the wrist and the four knuckles: these hardly move when the hand closes
        let palm = [0, 5, 9, 13, 17].map(|i| p[i]);
        let middle = (palm.iter().map(|q| q.0).sum::<f32>() / 5.0, palm.iter().map(|q| q.1).sum::<f32>() / 5.0);

        let away = |i: usize| (0..3).map(|k| (real[i * 3 + k] - real[k]).powi(2)).sum::<f32>().sqrt();
        // fingertip against knuckle, seen from the wrist; the thumb goes a different way in everybody's fist
        let fingers = [(8, 5), (12, 9), (16, 13), (20, 17)].map(|(tip, knuckle)| away(tip) / away(knuckle).max(1e-4));
        let open = fingers.iter().sum::<f32>() / 4.0;
        let (index, others) = (fingers[0], fingers[1].max(fingers[2]).max(fingers[3]));

        let half = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        let angle = turned(p[0], half(half(p[6], p[14]), p[10]));
        let (sin, cos) = angle.sin_cos();
        let (mut low, mut high) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        for i in [0, 1, 2, 3, 5, 6, 9, 10, 13, 14, 17, 18] {
            let (x, y) = (p[i].0 * cos + p[i].1 * sin, p[i].1 * cos - p[i].0 * sin);
            low = (low.0.min(x), low.1.min(y));
            high = (high.0.max(x), high.1.max(y));
        }
        let side = (high.0 - low.0).max(high.1 - low.1);
        let (x, y) = ((low.0 + high.0) / 2.0, (low.1 + high.1) / 2.0 - 0.1 * (high.1 - low.1));
        let square = Square { x: x * cos - y * sin, y: x * sin + y * cos, size: 2.0 * side, angle };
        Ok(Joints { square, sure, right, middle, open, index, others, tip: p[8].1 })
    }
}
