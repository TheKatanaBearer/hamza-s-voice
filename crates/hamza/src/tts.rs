//! Supertonic, a small neural voice that runs faster than real time on this CPU.
use anyhow::{Context, Result, anyhow, bail};
use common::{Config, models};
use fancy_regex::Regex;
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

/// What the speakers play.
pub const OUT_RATE: usize = 48000;
pub const VOICES: [&str; 10] = ["F1", "F2", "F3", "F4", "F5", "M1", "M2", "M3", "M4", "M5"];
const MOST_AT_ONCE: usize = 300;

/// Short openers rendered once and then played with no delay at all.
const CACHED: [&str; 20] = [
    "On it.", "Sure.", "Let me check.", "One sec.", "Let me look.", "Okay.", "Got it.", "Done.", "All done.", "Still on it.",
    "Almost there.", "Yeah?", "I'm here.", "Yeah, I'm here.", "Hey, what's up?", "Okay, turning myself off.",
    "No problem, I'll leave it.", "Bye for now.", "Should I go ahead?", "I just need a yes or a no.",
];

type Array = (Vec<i64>, Vec<f32>);

struct Style {
    text: Array,
    duration: Array,
}
impl Style {
    fn load(name: &str) -> Result<Style> {
        let f = models().join(format!("supertonic/voice_styles/{name}.json"));
        let j: Value = serde_json::from_slice(&std::fs::read(&f).with_context(|| format!("there is no voice {name}"))?)?;
        fn flat(v: &Value, out: &mut Vec<f32>) {
            match v {
                Value::Array(a) => a.iter().for_each(|x| flat(x, out)),
                v => out.push(v.as_f64().unwrap_or(0.0) as f32),
            }
        }
        let part = |k: &str| -> Result<Array> {
            let mut data = vec![];
            flat(&j[k]["data"], &mut data);
            let dims: Vec<i64> = serde_json::from_value(j[k]["dims"].clone())?;
            if dims.iter().product::<i64>() != data.len() as i64 {
                bail!("the voice {name} is damaged");
            }
            Ok((dims, data))
        };
        Ok(Style { text: part("style_ttl")?, duration: part("style_dp")? })
    }
}

/// There can be only one in a program.
fn environment() -> Result<&'static Environment> {
    static ONE: LazyLock<Result<Environment, String>> = LazyLock::new(|| {
        let dll = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("onnxruntime.dll");
        ort::init_from(&dll).map_err(|e| e.to_string())?.with_telemetry(false).build().map_err(|e| e.to_string())
    });
    ONE.as_ref().map_err(|e| anyhow!("{e}"))
}
/// A neural network that runs on this many processor cores.
pub fn load_model(path: &Path, cores: usize) -> Result<Session> {
    let problem = |e: String| anyhow!("{}: {e}", path.file_name().unwrap_or_default().to_string_lossy());
    Session::builder(environment()?)
        .map_err(|e| problem(e.to_string()))?
        .with_intra_threads(cores)
        .map_err(|e| problem(e.to_string()))?
        .commit_from_file(path)
        .map_err(|e| problem(e.to_string()))
}
fn session(file: &str) -> Result<Session> {
    load_model(&models().join("supertonic/onnx").join(file), 4)
}
fn floats(a: &Array) -> Result<ort::value::DynValue> {
    Ok(Tensor::from_array((a.0.clone(), a.1.clone()))?.into_dyn())
}

pub struct Synth {
    characters: Vec<i64>,
    durations: Session,
    encoder: Session,
    estimator: Session,
    vocoder: Session,
    rate: usize,
    chunk: usize,
    channels: usize,
    style: Style,
    name: String,
    speed: f32,
    steps: usize,
    cache: HashMap<&'static str, Vec<f32>>,
}

impl Synth {
    pub fn new(cfg: &Config) -> Result<Synth> {
        let dir = models().join("supertonic/onnx");
        let j: Value = serde_json::from_slice(&std::fs::read(dir.join("tts.json")).context("the voice is not downloaded")?)?;
        let n = |a: &str, b: &str| j[a][b].as_u64().map(|n| n as usize).with_context(|| format!("tts.json has no {a}.{b}"));
        let factor = n("ttl", "chunk_compress_factor")?;
        Ok(Synth {
            characters: serde_json::from_slice(&std::fs::read(dir.join("unicode_indexer.json"))?)?,
            durations: session("duration_predictor.onnx")?,
            encoder: session("text_encoder.onnx")?,
            estimator: session("vector_estimator.onnx")?,
            vocoder: session("vocoder.onnx")?,
            rate: n("ae", "sample_rate")?,
            chunk: n("ae", "base_chunk_size")? * factor,
            channels: n("ttl", "latent_dim")? * factor,
            style: Style::load(&cfg.voice)?,
            name: cfg.voice.clone(),
            speed: cfg.speech_speed.clamp(0.7, 2.0),
            steps: cfg.voice_quality.clamp(1, 100),
            cache: HashMap::new(),
        })
    }
    pub fn set_voice(&mut self, name: &str) -> Result<()> {
        self.style = Style::load(name)?;
        self.name = name.into();
        self.cache.clear();
        Ok(())
    }

    /// Render the openers once per voice and keep them on disk.
    pub fn warm(&mut self) -> Result<()> {
        let f = models().join(format!("phrases-{}-{}-{}.f32", self.name, self.speed, self.steps));
        if !self.load_cache(&f) {
            let mut out = vec![];
            for t in CACHED {
                let a = self.render(t)?;
                out.extend((a.len() as u32).to_le_bytes());
                out.extend(a.iter().flat_map(|x| x.to_le_bytes()));
                self.cache.insert(t, a);
            }
            std::fs::write(&f, out)?;
        }
        self.render("Warming up.").map(drop)
    }
    fn load_cache(&mut self, f: &Path) -> bool {
        let Ok(bytes) = std::fs::read(f) else { return false };
        let (mut rest, mut all) = (&bytes[..], HashMap::new());
        for t in CACHED {
            let Some((n, after)) = rest.split_first_chunk::<4>() else { return false };
            let Some((audio, after)) = after.split_at_checked(u32::from_le_bytes(*n) as usize * 4) else { return false };
            all.insert(t, audio.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect());
            rest = after;
        }
        self.cache = all;
        rest.is_empty()
    }

    /// Speech for the text, at OUT_RATE.
    pub fn render(&mut self, text: &str) -> Result<Vec<f32>> {
        if let Some(a) = self.cache.get(text) {
            return Ok(a.clone());
        }
        let mut a: Vec<f32> = vec![];
        for part in chunks(text, MOST_AT_ONCE) {
            if !a.is_empty() {
                a.resize(a.len() + self.rate * 3 / 10, 0.0);
            }
            a.extend(self.synthesize(&part)?);
        }
        // trim the model's own padding; the speaking loop adds a natural gap
        let loud = |x: &f32| x.abs() > 0.01;
        if let (Some(first), Some(last)) = (a.iter().position(loud), a.iter().rposition(loud)) {
            a = a[first.saturating_sub(800)..(last + 2500).min(a.len())].to_vec();
        }
        Ok(resample(&a, self.rate, OUT_RATE))
    }

    fn synthesize(&mut self, text: &str) -> Result<Vec<f32>> {
        let ids: Vec<i64> =
            prepare(text).chars().filter_map(|c| self.characters.get(c as usize).copied()).filter(|&id| id >= 0).collect();
        let n = ids.len();
        let ids = Tensor::from_array(([1, n], ids))?;
        let mask = || Tensor::from_array(([1, 1, n], vec![1f32; n]));

        let seconds = {
            let out = self.durations.run(
                ort::inputs!["text_ids" => ids.clone(), "style_dp" => floats(&self.style.duration)?, "text_mask" => mask()?],
            )?;
            out[0].try_extract_tensor::<f32>()?.1[0] / self.speed
        };
        let meaning: Array = {
            let out = self
                .encoder
                .run(ort::inputs!["text_ids" => ids, "style_ttl" => floats(&self.style.text)?, "text_mask" => mask()?])?;
            let (shape, data) = out[0].try_extract_tensor::<f32>()?;
            (shape.to_vec(), data.to_vec())
        };
        // start from noise and refine it a few times
        let length = (((seconds * self.rate as f32) as usize + self.chunk - 1) / self.chunk).max(1);
        let mut sound: Array =
            (vec![1, self.channels as i64, length as i64], (0..self.channels * length).map(|_| noise()).collect());
        for step in 0..self.steps {
            let out = self.estimator.run(ort::inputs![
                "noisy_latent" => floats(&sound)?,
                "text_emb" => floats(&meaning)?,
                "style_ttl" => floats(&self.style.text)?,
                "text_mask" => mask()?,
                "latent_mask" => Tensor::from_array(([1, 1, length], vec![1f32; length]))?,
                "current_step" => Tensor::from_array(([1], vec![step as f32]))?,
                "total_step" => Tensor::from_array(([1], vec![self.steps as f32]))?,
            ])?;
            let (shape, data) = out[0].try_extract_tensor::<f32>()?;
            sound = (shape.to_vec(), data.to_vec());
        }
        let out = self.vocoder.run(ort::inputs!["latent" => floats(&sound)?])?;
        Ok(out[0].try_extract_tensor::<f32>()?.1.to_vec())
    }
}

/// One normally distributed random number.
fn noise() -> f32 {
    let (a, b) = (1.0 - fastrand::f32(), fastrand::f32());
    (-2.0 * a.ln()).sqrt() * (std::f32::consts::TAU * b).cos()
}

/// The spelling the model was trained on, marked as English.
fn prepare(text: &str) -> String {
    let emoji = |c: &char| {
        matches!(*c as u32, 0x1F300..=0x1F5FF | 0x1F600..=0x1F64F | 0x1F680..=0x1F77F | 0x1F780..=0x1F9FF | 0x1FA00..=0x1FAFF
            | 0x2600..=0x27BF | 0x1F1E6..=0x1F1FF)
    };
    let mut t = String::new();
    for c in text.nfkd().filter(|c| !emoji(c)) {
        match c {
            '–' | '‑' | '—' => t.push('-'),
            '¯' | '_' | '[' | ']' | '|' | '/' | '#' | '→' | '←' => t.push(' '),
            '“' | '”' => t.push('"'),
            '‘' | '’' | '´' | '`' => t.push('\''),
            '♥' | '☆' | '♡' | '©' | '\\' => {}
            '@' => t.push_str(" at "),
            c => t.push(c),
        }
    }
    let mut t = t.replace("e.g.,", "for example, ").replace("i.e.,", "that is, ");
    for p in [',', '.', '!', '?', ';', ':', '\''] {
        t = t.replace(&format!(" {p}"), &p.to_string());
    }
    static DOUBLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(["'])\1+"#).unwrap());
    let t = DOUBLE.replace_all(&t, "$1").split_whitespace().collect::<Vec<_>>().join(" ");
    let ended = t.ends_with(['.', '!', '?', ';', ':', ',', '\'', '"', ')', ']', '}', '…', '。', '」', '』', '】', '〉', '》', '›', '»']);
    format!("<en>{t}{}</en>", if ended { "" } else { "." })
}

/// Long text in pieces of at most `most` characters where possible, cut between sentences.
fn chunks(text: &str, most: usize) -> Vec<String> {
    const SHORT: [&str; 19] = [
        "Mr.", "Mrs.", "Ms.", "Dr.", "Prof.", "Sr.", "Jr.", "Ph.D.", "etc.", "e.g.", "i.e.", "vs.", "Inc.", "Ltd.", "Co.", "Corp.",
        "St.", "Ave.", "Blvd.",
    ];
    let mut out: Vec<String> = vec![];
    let (mut piece, mut sentence) = (String::new(), String::new());
    let mut finish = |sentence: &mut String, last: bool| {
        if !piece.is_empty() && piece.chars().count() + sentence.chars().count() + 1 > most {
            out.push(std::mem::take(&mut piece));
        }
        if !piece.is_empty() && !sentence.is_empty() {
            piece.push(' ');
        }
        piece.push_str(&std::mem::take(sentence));
        if last && !piece.is_empty() {
            out.push(std::mem::take(&mut piece));
        }
    };
    for word in text.split_whitespace() {
        if !sentence.is_empty() {
            sentence.push(' ');
        }
        sentence.push_str(word);
        let initial = word.len() == 2 && word.as_bytes()[0].is_ascii_uppercase() && word.ends_with('.');
        if word.ends_with(['.', '!', '?']) && !initial && !SHORT.iter().any(|s| word.ends_with(s)) {
            finish(&mut sentence, false);
        }
    }
    finish(&mut sentence, true);
    out
}

/// Change the sample rate, with a windowed sinc filter.
pub fn resample(a: &[f32], from: usize, to: usize) -> Vec<f32> {
    if from == to || a.is_empty() {
        return a.to_vec();
    }
    fn gcd(a: usize, b: usize) -> usize {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    fn bessel(x: f64) -> f64 {
        let (mut sum, mut term) = (1.0, 1.0);
        for k in 1..40 {
            term *= (x / (2.0 * k as f64)).powi(2);
            sum += term;
        }
        sum
    }
    let g = gcd(from, to);
    let (up, down) = (to / g, from / g);
    let pass = (to as f64 / from as f64).min(1.0) * 0.96; // the highest frequency kept
    let half = (32.0 / pass).ceil() as isize;
    let kernel = |x: f64| {
        let w = x / half as f64;
        if w.abs() >= 1.0 {
            return 0.0;
        }
        let s = if x == 0.0 { 1.0 } else { (std::f64::consts::PI * x * pass).sin() / (std::f64::consts::PI * x * pass) };
        pass * s * bessel(9.0 * (1.0 - w * w).sqrt()) / bessel(9.0)
    };
    let filters: Vec<Vec<f32>> =
        (0..up).map(|p| (1 - half..=half).map(|k| kernel(k as f64 - p as f64 / up as f64) as f32).collect()).collect();
    (0..(a.len() * up).div_ceil(down))
        .map(|i| {
            let (at, phase) = (i * down / up, i * down % up);
            let start = at as isize + 1 - half;
            let skip = (-start).max(0) as usize;
            let samples = &a[(start.max(0) as usize).min(a.len())..];
            filters[phase].iter().skip(skip).zip(samples).map(|(f, s)| f * s).sum()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spelling() {
        assert_eq!(prepare("It’s “fine” – e.g., 5/6 😀"), "<en>It's \"fine\" - for example, 5 6.</en>");
        assert_eq!(prepare("Hi there !"), "<en>Hi there!</en>");
    }
    #[test]
    fn long_text_is_cut_between_sentences() {
        let text = "Dr. Smith spoke. ".repeat(30);
        let c = chunks(&text, 100);
        assert!(c.len() > 1 && c.iter().all(|x| x.len() <= 100 && x.ends_with("spoke.")), "{c:?}");
        assert_eq!(c.join(" "), text.trim());
        assert_eq!(chunks("Hi", 300), ["Hi"]);
    }
    #[test]
    fn resampling_keeps_a_tone() {
        let tone = |rate: usize| -> Vec<f32> {
            (0..rate / 2).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin()).collect()
        };
        for (from, to) in [(44100, 48000), (48000, 16000), (44100, 16000)] {
            let (got, want) = (resample(&tone(from), from, to), tone(to));
            assert!(got.len().abs_diff(want.len()) <= 1);
            let worst = got.iter().zip(&want).skip(400).take(want.len() - 800).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(worst < 0.005, "{from} to {to}: off by {worst}");
        }
    }
}
