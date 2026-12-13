//! Everything that touches sound: echo cancellation, turn-taking, speech to text, and speaking.
//!
//! All of it runs on this PC. The microphone stays open while the assistant talks; echo cancellation removes
//! its own voice, so the user can interrupt at any moment.
use crate::audio::{self, Stream, Using};
use crate::text::*;
use crate::tts::{OUT_RATE, Synth, resample};
use crate::{Event, now, print};
use anyhow::{Context, Result, anyhow, bail};
use common::{Config, models};
use sherpa_onnx::*;
use sonora::{AudioProcessing, StreamConfig, config as apm};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const MIC_RATE: usize = 16000;
/// Samples in one block, the unit of everything below.
const BLOCK: usize = 512;
const OUT_FRAME: usize = OUT_RATE / 100; // 10 ms, the echo canceller's frame size
const MIC_FRAME: usize = MIC_RATE / 100;
/// Seconds in one block.
const STEP: f64 = BLOCK as f64 / MIC_RATE as f64;
/// Blocks kept from before speech was noticed, so the first word is never clipped: half a second.
const BEFORE: usize = 16;
const LEADS: [usize; 2] = [9, 11];
/// Within one utterance, anything this much quieter than its loudest speech is somebody else, or a video.
const FAR: f32 = 0.22;

/// A number shared between threads.
#[derive(Default)]
pub struct Shared(AtomicU64);
impl Shared {
    pub fn get(&self) -> f64 {
        f64::from_bits(self.0.load(Relaxed))
    }
    pub fn set(&self, v: f64) {
        self.0.store(v.to_bits(), Relaxed);
    }
}

fn loudness(a: &[f32]) -> f32 {
    (a.iter().map(|x| x * x).sum::<f32>() / a.len().max(1) as f32).sqrt()
}
/// The level that three quarters of these stay below.
fn upper_quarter(levels: &VecDeque<f32>) -> f32 {
    if levels.is_empty() {
        return 0.0;
    }
    let mut v: Vec<f32> = levels.iter().copied().collect();
    v.sort_by(f32::total_cmp);
    let at = 0.75 * (v.len() - 1) as f32;
    let (low, part) = (at as usize, at.fract());
    v[low] + (v[(low + 1).min(v.len() - 1)] - v[low]) * part
}
fn loudest(levels: &[f32], n: usize) -> f32 {
    let mut v = levels.to_vec();
    v.sort_by(|a, b| b.total_cmp(a));
    v.truncate(n);
    v.iter().sum::<f32>() / v.len().max(1) as f32
}

/// Tells the user, who is close to the microphone, from people talking further away.
///
/// It learns how loud the room is and only lets through speech that clearly stands out from it.
struct NearVoice {
    ratio: f32,
    room: VecDeque<f32>,
    level: f32,
    open_for: usize,
    /// Levels in the current utterance, bridging short gaps between words.
    speech: Vec<f32>,
    held: usize,
}
impl NearVoice {
    fn new(ratio: f32) -> NearVoice {
        NearVoice { ratio, room: VecDeque::new(), level: 0.0, open_for: 0, speech: vec![], held: 0 }
    }
    fn learn(&mut self, level: f32) {
        self.room.push_back(level);
        if self.room.len() > 250 {
            self.room.pop_front();
        }
    }
    fn hear(&mut self, block: &[f32], speech: bool) -> bool {
        let level = loudness(block);
        self.level = level.max(0.75 * self.level + 0.25 * level);
        if self.room.len() < 30 {
            self.learn(level); // first second: just learn the room
            return false;
        }
        let limit = (self.ratio * upper_quarter(&self.room)).max(0.002);
        let near = speech && self.level > limit * if self.open_for > 0 { 0.6 } else { 1.0 };
        self.open_for = if near { self.open_for + 1 } else { 0 };
        if !near || self.open_for > 400 {
            self.learn(level); // 13 s without a break is the room, not a sentence
        }
        if near {
            if self.open_for == 1 && self.held == 0 {
                self.speech.clear();
            }
            self.speech.push(level);
            self.held = 13;
        } else {
            self.held = self.held.saturating_sub(1);
        }
        near
    }
    /// How loud the loudest speech of this utterance is.
    fn peak(&self) -> f32 {
        if self.speech.len() >= 8 { loudest(&self.speech, 8) } else { 0.0 }
    }
    /// After an utterance: was it long and loud enough to be someone at the microphone?
    fn was_user(&self) -> bool {
        let stands_out = loudest(&self.speech, 8) / upper_quarter(&self.room).max(1e-4) / self.ratio;
        let n = self.speech.len(); // a quick "no" or "stop" is short, so it has to be clearly louder
        (n >= 10 && stands_out > 1.4) || (n >= 4 && stands_out > 1.9)
    }
    fn forget(&mut self) {
        self.speech.clear();
        self.held = 0;
    }
}

/// Removes Hamza's own voice, and noise, from what the microphone hears.
struct Cleaner(AudioProcessing);
impl Cleaner {
    const MIC: StreamConfig = StreamConfig::new(MIC_RATE as u32, 1);
    const OUT: StreamConfig = StreamConfig::new(OUT_RATE as u32, 1);
    fn new(cfg: &Config) -> Cleaner {
        let quieten = cfg.noise_suppression;
        Cleaner(
            AudioProcessing::builder()
                .config(apm::Config {
                    echo_canceller: Some(Default::default()),
                    high_pass_filter: Some(Default::default()),
                    noise_suppression: quieten.then(Default::default),
                    // it would boost the crowd
                    gain_controller2: (!quieten).then(|| apm::GainController2 {
                        adaptive_digital: Some(Default::default()),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .capture_config(Self::MIC)
                .render_config(Self::OUT)
                .build(),
        )
    }
    fn whole(a: &[f32]) -> Vec<i16> {
        a.iter().map(|x| (x.clamp(-1.0, 1.0) * 32767.0) as i16).collect()
    }
    /// Show it what the speakers are playing.
    fn played(&mut self, frame: &[f32]) -> Result<()> {
        let mut out = vec![0; frame.len()];
        self.0.process_render_i16(&Self::whole(frame), &mut out).map_err(|e| anyhow!("{e:?}"))
    }
    fn clean(&mut self, frame: &[f32]) -> Result<Vec<f32>> {
        let mut out = vec![0; frame.len()];
        self.0.process_capture_i16(&Self::whole(frame), &mut out).map_err(|e| anyhow!("{e:?}"))?;
        Ok(out.iter().map(|&x| x as f32 / 32768.0).collect())
    }
}

/// One stretch of speech, growing while the user talks.
#[derive(Default)]
struct Utterance {
    audio: Mutex<Vec<f32>>,
}
impl Utterance {
    fn blocks(&self) -> usize {
        self.audio.lock().unwrap().len() / BLOCK
    }
    fn part(&self, from: usize, to: usize) -> Vec<f32> {
        self.audio.lock().unwrap()[from * BLOCK..to * BLOCK].to_vec()
    }
}
type Current = Option<Arc<Utterance>>;
fn is_same(a: &Current, b: &Arc<Utterance>) -> bool {
    a.as_ref().is_some_and(|a| Arc::ptr_eq(a, b))
}

struct Job {
    n: u64,
    speech: Arc<Utterance>,
    /// The user's own part, in blocks.
    first: usize,
    end: usize,
    /// How many blocks of silence it ends with.
    quiet: usize,
}

#[derive(Default)]
struct Playing {
    queue: VecDeque<(Vec<f32>, usize)>,
    /// Grows when everything still to be said is dropped.
    generation: u64,
    /// Sentences not rendered yet.
    waiting: usize,
}

/// Speech being written out while it is spoken, for the orb.
#[derive(Default)]
struct Live {
    current: Current,
    /// The proper text up to the last pause, and the block where that was.
    settled: Option<(Arc<Utterance>, String, usize)>,
    partial: String,
}

type ShowLive = Box<dyn Fn(f64, &str, f64) -> bool + Send + Sync>;

pub struct Voice {
    cfg: Config,
    inbox: Sender<Event>,
    asr: OfflineRecognizer,
    vad: VoiceActivityDetector,
    playing: Mutex<Playing>,
    live: Mutex<Live>,
    streams: Mutex<Option<(Stream, Stream)>>,
    using: Mutex<Option<Using>>,
    texts: Sender<(u64, String)>,
    mic: Sender<Vec<f32>>,
    reference: Mutex<VecDeque<Vec<f32>>>,
    delay: AtomicU64,
    /// Should these words, spoken since then and for this long, be written out as they are spoken?
    pub show_live: OnceLock<ShowLive>,
    paused: AtomicBool,
    active: AtomicBool,
    user_talking: AtomicBool,
    pausing: AtomicBool,
    deciding: AtomicBool,
    pub last_mic: Shared,
    pub last_sound: Shared,
    // For the orb: how loud each side is, when this utterance began, and when one was too faint.
    pub mic_level: Shared,
    pub voice_level: Shared,
    pub started: Shared,
    pub too_faint: Shared,
    /// A made-up room instead of a real one, for tests.
    pub simulated: Option<Room>,
}

/// What a simulated microphone hears besides Hamza's own echo.
#[derive(Default)]
pub struct Room {
    pub speech: Mutex<VecDeque<f32>>,
    /// Loudness of the steady noise.
    pub noise: f32,
}

pub fn recognizer() -> Result<OfflineRecognizer> {
    let dir = models().join("sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8");
    let file = |n: &str| Some(dir.join(n).to_string_lossy().into_owned());
    let mut c = OfflineRecognizerConfig::default();
    c.model_config.transducer =
        OfflineTransducerModelConfig { encoder: file("encoder.int8.onnx"), decoder: file("decoder.int8.onnx"), joiner: file("joiner.int8.onnx") };
    c.model_config.tokens = file("tokens.txt");
    c.model_config.num_threads = 4;
    c.model_config.provider = Some("cpu".into());
    c.model_config.model_type = Some("nemo_transducer".into());
    c.decoding_method = Some("greedy_search".into());
    OfflineRecognizer::create(&c).context("speech recognition did not load; run setup again")
}
fn detector(cfg: &Config) -> Result<VoiceActivityDetector> {
    let mut v = VadModelConfig::default();
    v.silero_vad = SileroVadModelConfig {
        model: Some(models().join("silero_vad.onnx").to_string_lossy().into_owned()),
        threshold: cfg.mic_sensitivity,
        min_silence_duration: 0.1,
        min_speech_duration: 0.1,
        window_size: BLOCK as i32,
        max_speech_duration: 20.0,
    };
    v.sample_rate = MIC_RATE as i32;
    v.num_threads = 1;
    v.provider = Some("cpu".into());
    VoiceActivityDetector::create(&v, 60.0).context("the speech detector did not load; run setup again")
}

impl Voice {
    pub fn new(cfg: &Config, inbox: Sender<Event>, simulated: Option<Room>) -> Result<Arc<Voice>> {
        let own = cfg.clone();
        let loading = std::thread::spawn(move || -> Result<Synth> {
            let mut s = Synth::new(&own)?;
            s.warm()?;
            Ok(s)
        });
        let (asr, vad) = (recognizer()?, detector(cfg)?);
        let synth = loading.join().map_err(|_| anyhow!("the voice did not load"))??;
        let (texts, to_say) = channel();
        let (mic, heard) = channel();
        let v = Arc::new(Voice {
            cfg: cfg.clone(),
            inbox,
            asr,
            vad,
            playing: Default::default(),
            live: Default::default(),
            streams: Default::default(),
            using: Default::default(),
            texts,
            mic,
            reference: Default::default(),
            delay: Default::default(),
            show_live: OnceLock::new(),
            paused: Default::default(),
            active: Default::default(),
            user_talking: Default::default(),
            pausing: Default::default(),
            deciding: Default::default(),
            last_mic: Default::default(),
            last_sound: Default::default(),
            mic_level: Default::default(),
            voice_level: Default::default(),
            started: Default::default(),
            too_faint: Default::default(),
            simulated,
        });
        v.transcribe(&vec![0.0; MIC_RATE]);
        if v.simulated.is_some() || v.wanted().is_some() {
            if let Err(e) = v.open() {
                print(&format!("   (sound not ready: {e:#})")); // just connected, perhaps; supervise keeps trying
            }
        }
        let (a, b, c) = (v.clone(), v.clone(), v.clone());
        std::thread::spawn(move || a.speak_loop(synth, to_say));
        std::thread::spawn(move || b.listen_loop(heard));
        std::thread::spawn(move || c.live_loop());
        Ok(v)
    }

    // ---- devices ----
    /// The microphone and speakers to use now, or None if there is no such microphone.
    pub fn wanted(&self) -> Option<Using> {
        audio::choose(&self.cfg.listen_on, self.cfg.mic.as_deref())
    }
    /// Have the earphones or the microphone been swapped for others since it was opened?
    pub fn outdated(&self, wanted: &Using) -> bool {
        self.using.lock().unwrap().as_ref().is_some_and(|u| !u.same(wanted))
    }
    pub fn active(&self) -> bool {
        self.active.load(Relaxed)
    }

    /// Start the microphone and speakers that are wanted at this moment.
    pub fn open(self: &Arc<Self>) -> Result<()> {
        if self.simulated.is_some() {
            let me = self.clone();
            self.active.store(true, Relaxed);
            self.last_mic.set(now());
            std::thread::spawn(move || me.simulate());
            return Ok(());
        }
        let Some(using) = self.wanted() else { bail!("the microphone is not connected") };
        let lost = || {
            let me = self.clone();
            move || me.last_mic.set(0.0) // supervise opens them again
        };
        let open_speakers = |to| {
            let me = self.clone();
            audio::play(to, OUT_RATE, OUT_FRAME, move |b| me.on_play(b), lost())
        };
        let mut out = Err(anyhow!("no speakers"));
        let mut place = "the default speakers".to_string();
        for s in &using.speakers {
            out = open_speakers(Some(s));
            if out.is_ok() {
                place = s.name();
                break;
            }
        }
        if using.speakers.is_empty() {
            out = open_speakers(None);
        }
        let out = out?;
        let me = self.clone();
        let mic = audio::record(&using.mic, MIC_RATE, move |a| me.on_mic(a.to_vec()), lost())?;
        self.delay.store(((out.latency + mic.latency) * 1000.0) as u64, Relaxed);
        print(&format!("   (listening on {}, speaking on {place})", using.mic.name()));
        *self.streams.lock().unwrap() = Some((mic, out));
        *self.using.lock().unwrap() = Some(using);
        self.last_mic.set(now());
        self.active.store(true, Relaxed);
        Ok(())
    }
    pub fn shut(&self) {
        self.active.store(false, Relaxed);
        self.user_talking.store(false, Relaxed);
        self.hush();
        let streams = self.streams.lock().unwrap().take();
        drop(streams);
    }

    fn on_mic(&self, audio: Vec<f32>) {
        self.last_mic.set(now());
        let _ = self.mic.send(audio);
    }
    fn on_play(&self, out: &mut [f32]) {
        out.fill(0.0);
        let mut filled = 0;
        {
            let mut p = self.playing.lock().unwrap();
            while filled < out.len() && !self.paused.load(Relaxed) {
                let Some((a, at)) = p.queue.front_mut() else { break };
                let n = (a.len() - *at).min(out.len() - filled);
                out[filled..filled + n].copy_from_slice(&a[*at..*at + n]);
                (filled, *at) = (filled + n, *at + n);
                if *at == a.len() {
                    p.queue.pop_front();
                }
            }
        }
        self.voice_level.set(loudness(out) as f64);
        if filled > 0 {
            self.last_sound.set(now());
        }
        self.reference.lock().unwrap().push_back(out.to_vec());
    }

    /// A room with a person, some noise, and Hamza's voice coming back from the speakers 60 ms later.
    fn simulate(&self) {
        let room = self.simulated.as_ref().unwrap();
        let (mut echo, mut next) = (VecDeque::from(vec![vec![0.0; MIC_FRAME]; 6]), Instant::now());
        while self.active() {
            let mut out = vec![0.0; OUT_FRAME];
            self.on_play(&mut out);
            echo.push_back(out.chunks(OUT_RATE / MIC_RATE).map(|c| 0.25 * c.iter().sum::<f32>() / c.len() as f32).collect());
            let mut mic: Vec<f32> = echo.pop_front().unwrap();
            let mut speech = room.speech.lock().unwrap();
            for m in &mut mic {
                *m += speech.pop_front().unwrap_or(0.0) + room.noise * (fastrand::f32() * 2.0 - 1.0);
            }
            drop(speech);
            self.on_mic(mic);
            next += Duration::from_millis(10);
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    }

    // ---- speaking ----
    pub fn say(&self, text: &str) {
        let text = speakable(text);
        if self.active() && has_words(&text) {
            // with no speakers open it would wait to be heard for ever
            let mut p = self.playing.lock().unwrap();
            p.waiting += 1;
            let _ = self.texts.send((p.generation, text));
        }
    }
    fn speak_loop(&self, mut synth: Synth, texts: Receiver<(u64, String)>) {
        for (generation, text) in texts {
            let current = || self.playing.lock().unwrap().generation == generation;
            let audio = if current() { synth.render(&text) } else { Ok(vec![]) };
            let mut p = self.playing.lock().unwrap();
            match audio {
                Ok(a) if p.generation == generation && !a.is_empty() => {
                    let gap = if text.ends_with(['.', '!', '?']) { 0.18 } else { 0.05 };
                    p.queue.push_back((a, 0));
                    p.queue.push_back((vec![0.0; (OUT_RATE as f64 * gap) as usize], 0));
                }
                Err(e) => print(&format!("   (voice problem: {e:#})")),
                _ => {}
            }
            p.waiting -= 1;
        }
    }
    pub fn speaking(&self) -> bool {
        let p = self.playing.lock().unwrap();
        !p.queue.is_empty() || p.waiting > 0
    }
    pub fn paused(&self) -> bool {
        self.paused.load(Relaxed)
    }
    /// Stop talking now and forget what was still to be said.
    pub fn hush(&self) {
        let mut p = self.playing.lock().unwrap();
        p.generation += 1;
        p.queue.clear();
        self.paused.store(false, Relaxed);
    }
    /// Carry on talking after a pause that turned out not to matter.
    pub fn resume(&self) {
        self.paused.store(false, Relaxed);
    }

    // ---- listening ----
    pub fn user_talking(&self) -> bool {
        self.user_talking.load(Relaxed)
    }
    /// The words of the current utterance so far.
    pub fn partial(&self) -> String {
        self.live.lock().unwrap().partial.clone()
    }
    fn shown(&self, text: &str, blocks: usize) -> bool {
        self.show_live.get().is_some_and(|f| f(self.started.get(), text, blocks as f64 * STEP))
    }

    pub fn transcribe(&self, audio: &[f32]) -> String {
        let s = self.asr.create_stream();
        s.accept_waveform(MIC_RATE as i32, audio);
        self.asr.decode(&s);
        s.get_result().map(|r| r.text.trim().to_string()).unwrap_or_default()
    }

    /// One utterance, the last `quiet` blocks of it silent. A lone "yes" is often lost when surrounded by room noise,
    /// so if a short answer comes out empty, cut it closer and try again.
    fn transcribe_turn(&self, audio: &[f32], quiet: usize) -> String {
        let (text, n) = (self.transcribe(audio), audio.len() / BLOCK);
        if n < 60 && is_empty_or_yeah(&text) {
            for lead in LEADS.into_iter().filter(|&l| n > l) {
                let end = (n - quiet.saturating_sub(5).min(n)).max(lead + 1);
                let again = self.transcribe(&audio[lead * BLOCK..end * BLOCK]);
                if !again.is_empty() {
                    return again;
                }
            }
        }
        text
    }

    /// Write out what is being said while it is being said. Only for show: the finished text comes from `listen`.
    /// It decodes a few seconds at a time, so it stays quick however long the user talks.
    fn live_loop(&self) {
        let (mut mine, mut kept, mut start, mut n): (Current, String, usize, usize) = Default::default();
        loop {
            std::thread::sleep(Duration::from_millis(150));
            let (speech, settled, partial) = {
                let l = self.live.lock().unwrap();
                (l.current.clone(), l.settled.clone(), l.partial.clone())
            };
            let Some(speech) = speech else {
                mine = None;
                continue;
            };
            if !is_same(&mine, &speech) {
                (mine, kept, start, n) = (Some(speech.clone()), String::new(), 0, 0);
            }
            if let Some((s, text, end)) = settled {
                if Arc::ptr_eq(&s, &speech) && end > start {
                    (kept, start) = (text + " ", end);
                }
            }
            let blocks = speech.blocks();
            let busy = self.pausing.load(Relaxed) || self.deciding.load(Relaxed);
            if busy || blocks < n.max(start) + 12 || !self.shown(&partial, blocks) {
                continue;
            }
            let began = Instant::now();
            n = blocks;
            let text = kept.clone() + &self.transcribe(&speech.part(start, n));
            let mut l = self.live.lock().unwrap();
            if is_same(&l.current, &speech) && !self.pausing.load(Relaxed) {
                l.partial = text.clone();
            }
            drop(l);
            if (n - start) as f64 * STEP > 4.0 {
                (kept, start) = (text + " ", n);
            }
            std::thread::sleep(began.elapsed().min(Duration::from_secs(1))); // leave the processor some air
        }
    }

    /// Turns finished stretches into text. A long request is transcribed in pieces: `base` is its text up to block `done`.
    fn decode_loop(&self, jobs: Receiver<Job>, result: Arc<Mutex<Option<(u64, String)>>>) {
        let (mut mine, mut base, mut done): (Current, String, usize) = Default::default();
        while let Ok(mut job) = jobs.recv() {
            while let Ok(newer) = jobs.try_recv() {
                job = newer; // the user went on talking: only the newest matters
            }
            if !is_same(&mine, &job.speech) {
                (mine, base, done) = (Some(job.speech.clone()), String::new(), 0);
            }
            self.deciding.store(true, Relaxed);
            if job.first > done {
                (base, done) = (String::new(), job.first); // what came before was somebody else
            }
            let piece = self.transcribe_turn(&job.speech.part(done, job.end), job.quiet);
            let text = format!("{base} {piece}").trim().to_string();
            if (job.end - done) as f64 * STEP > 6.0 {
                (base, done) = (text.clone(), job.end);
            }
            self.deciding.store(false, Relaxed);
            let show = !text.is_empty() && self.shown(&text, job.end);
            let mut l = self.live.lock().unwrap();
            if !text.is_empty() && is_same(&l.current, &job.speech) {
                l.settled = Some((job.speech.clone(), text.clone(), job.end));
                if show {
                    l.partial = text.clone();
                }
            }
            drop(l);
            *result.lock().unwrap() = Some((job.n, text));
        }
    }

    fn listen_loop(self: Arc<Self>, heard: Receiver<Vec<f32>>) {
        let (jobs, todo) = channel();
        let result = Arc::new(Mutex::new(None));
        let (me, out) = (self.clone(), result.clone());
        std::thread::spawn(move || me.decode_loop(todo, out));
        let mut job = 0;
        while let Err(e) = self.listen(&heard, &jobs, &result, &mut job) {
            print(&format!("   (listening problem, starting again: {e:#})"));
            self.live.lock().unwrap().current = None;
            self.user_talking.store(false, Relaxed);
            self.resume();
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn listen(
        &self,
        heard: &Receiver<Vec<f32>>,
        jobs: &Sender<Job>,
        result: &Mutex<Option<(u64, String)>>,
        job: &mut u64,
    ) -> Result<()> {
        let gate = self.cfg.noise_suppression;
        let (mut cleaner, mut near) = (Cleaner::new(&self.cfg), NearVoice::new(self.cfg.noise_margin));
        let (mut raw, mut window): (Vec<f32>, Vec<f32>) = Default::default();
        let mut before: VecDeque<Vec<f32>> = VecDeque::new();
        // for a while after the user spoke, much quieter voices are not the user
        let (mut floor, mut floor_until) = (0.0, 0.0);
        let (mut speech, mut levels): (Current, Vec<f32>) = (None, vec![]);
        let (mut silence, mut voiced, mut asked, mut interrupted) = (0.0, 0.0, false, false);
        loop {
            while window.len() < BLOCK {
                raw.extend(heard.recv().context("the microphone thread is gone")?);
                while raw.len() >= MIC_FRAME {
                    let played: Vec<_> = self.reference.lock().unwrap().drain(..).collect();
                    for frame in played {
                        cleaner.played(&frame)?;
                    }
                    let _ = cleaner.0.set_stream_delay_ms(self.delay.load(Relaxed) as i32);
                    window.extend(cleaner.clean(&raw[..MIC_FRAME])?);
                    raw.drain(..MIC_FRAME);
                }
            }
            let block: Vec<f32> = window.drain(..BLOCK).collect();
            self.vad.accept_waveform(&block);
            let detected = self.vad.detected();
            let talking = if gate { near.hear(&block, detected) } else { detected };
            while !self.vad.is_empty() {
                self.vad.pop();
            }
            self.mic_level.set(loudness(&block) as f64);

            let Some(current) = speech.clone() else {
                before.push_back(block);
                if before.len() > BEFORE {
                    before.pop_front();
                }
                if !talking || (gate && near.level < floor && now() < floor_until) {
                    continue;
                }
                levels = vec![0.0; before.len()];
                (silence, voiced, asked, interrupted) = (0.0, 0.0, false, false);
                let new = Arc::new(Utterance { audio: Mutex::new(before.iter().flatten().copied().collect()) });
                self.started.set(now() - 0.2);
                self.pausing.store(false, Relaxed);
                let mut l = self.live.lock().unwrap();
                l.partial.clear();
                l.current = Some(new.clone());
                drop(l);
                self.user_talking.store(true, Relaxed);
                speech = Some(new);
                continue;
            };

            current.audio.lock().unwrap().extend(&block);
            levels.push(if gate { near.level } else { 1.0 });
            let faint = if gate { FAR * near.peak() } else { 0.0 };
            if talking && levels[levels.len() - 1] >= faint {
                (silence, voiced, asked) = (0.0, voiced + STEP, false);
                if voiced > 0.22 && !interrupted && self.cfg.interruptible && self.speaking() {
                    interrupted = true; // go quiet first, decide what it was afterwards
                    self.paused.store(true, Relaxed);
                }
            } else {
                silence += STEP;
            }
            self.pausing.store(silence >= 0.12, Relaxed);
            let blocks = levels.len();
            if silence >= 0.12 && !asked {
                // start transcribing before we are sure the user has finished
                (*job, asked) = (*job + 1, true);
                // A quieter voice may have been talking before the user began: leave that part out.
                let first = levels.iter().position(|&x| x >= faint * 1.6 && x > 0.0).unwrap_or(0).saturating_sub(BEFORE);
                let quiet = (silence / STEP).round() as usize;
                let _ = jobs.send(Job { n: *job, speech: current.clone(), first, end: blocks, quiet });
            }
            let text = if asked {
                result.lock().unwrap().as_ref().filter(|(n, _)| n == job).map(|(_, t)| t.clone())
            } else {
                None
            };
            let length = blocks as f64 * STEP;
            match &text {
                None if length < 40.0 => continue,
                Some(t) => {
                    // long requests have longer pauses
                    let enough = self.cfg.pause_seconds + if length > 8.0 { 0.4 } else { 0.0 };
                    if silence + 0.1 < if is_unfinished(t) { enough.max(1.3) } else { enough } {
                        continue;
                    }
                }
                None => {}
            }

            // the user has finished
            speech = None;
            self.live.lock().unwrap().current = None;
            self.user_talking.store(false, Relaxed);
            before.clear();
            let mut text = text.unwrap_or_default();
            if gate {
                if !near.was_user() {
                    if has_words(&text) {
                        self.too_faint.set(now());
                    }
                    text.clear(); // a scrap of someone else's conversation
                } else if has_words(&text) {
                    (floor, floor_until) = (FAR * near.peak(), now() + 15.0);
                }
                near.forget();
            }
            if interrupted && (!has_words(&text) || is_backchannel(&text)) {
                self.resume(); // a cough or an "mm-hm": carry on where we were
                continue;
            }
            if has_words(&text) {
                let _ = self.inbox.send(Event::Said(text, self.started.get()));
            }
        }
    }
}

/// 16-bit WAV as one channel at the microphone's rate, for tests.
pub fn read_wav(path: &std::path::Path) -> Result<Vec<f32>> {
    let w = std::fs::read(path)?;
    let n = |at: usize| w.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).context("not a WAV file");
    let (mut at, mut rate, mut channels) = (12, MIC_RATE, 1);
    loop {
        let (id, size) = (w.get(at..at + 4).context("no sound in this file")?, n(at + 4)?);
        let body = at + 8;
        if id == b"fmt " {
            (rate, channels) = (n(body + 4)?, w[body + 2] as usize);
        } else if id == b"data" {
            let data = &w[body..(body + size).min(w.len())];
            let one: Vec<f32> =
                data.chunks_exact(2 * channels).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
            return Ok(resample(&one, rate, MIC_RATE));
        }
        at = body + size + size % 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quartile_like_numpy() {
        // np.percentile([1, 2, 3, 4], 75) == 3.25
        assert_eq!(upper_quarter(&VecDeque::from([4.0, 1.0, 3.0, 2.0])), 3.25);
    }
    #[test]
    fn only_near_voices_count() {
        let block = |level: f32| vec![level; BLOCK];
        let mut n = NearVoice::new(2.5);
        for _ in 0..60 {
            assert!(!n.hear(&block(0.01), false));
        }
        assert!(!n.hear(&block(0.015), true), "someone further away");
        for _ in 0..12 {
            assert!(n.hear(&block(0.1), true), "the user");
        }
        assert!(n.was_user() && (n.peak() - 0.1).abs() < 1e-4);
    }
}
