//! Builds Hamza, puts it in bin/, and downloads the speech and hand models. Safe to run again.
//!
//! ```text
//! cargo run --release -p setup
//! ```
use anyhow::{Context, Result, bail};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const PROGRAMS: [&str; 3] = ["hamza.exe", "hamzaw.exe", "tools.exe"];
const LIBRARIES: [&str; 3] = ["sherpa-onnx-c-api.dll", "onnxruntime.dll", "onnxruntime_providers_shared.dll"];
const RECOGNITION: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models";
const PARAKEET: &str = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8";
// always this version of the voice, whatever is published later
const VOICE: &str = "https://huggingface.co/Supertone/supertonic-3/resolve/724fb5abbf5502583fb520898d45929e62f02c0b";

// always these versions of the hand models
const HANDS: [&str; 2] = [
    "palm_detection_mediapipe/resolve/233e619dcea1759bf6de707b9b904fe30881ea55/palm_detection_mediapipe_2023feb.onnx",
    "handpose_estimation_mediapipe/resolve/4b2a0b446e5cf2f11fb6b2c7251091c035d2c1f7/handpose_estimation_mediapipe_2023feb.onnx",
];

fn run(program: impl AsRef<OsStr>, args: &[&OsStr], at: &Path) -> Result<()> {
    let name = program.as_ref().to_string_lossy().into_owned();
    let done = Command::new(program).args(args).current_dir(at).status().with_context(|| format!("{name} did not start"))?;
    if !done.success() {
        bail!("{name} failed");
    }
    Ok(())
}
/// Under a temporary name first, so that a broken download is never mistaken for a finished one.
fn download(url: &str, to: &Path) -> Result<()> {
    if to.exists() {
        return Ok(());
    }
    let folder = to.parent().context("no folder")?;
    fs::create_dir_all(folder)?;
    println!("downloading {}...", to.file_name().unwrap_or_default().to_string_lossy());
    let part = to.with_extension("part");
    run(windows("curl.exe"), &["-sSfL".as_ref(), "-o".as_ref(), part.as_ref(), url.as_ref()], folder)?;
    Ok(fs::rename(part, to)?)
}
/// A program that comes with Windows.
fn windows(program: &str) -> PathBuf {
    Path::new(&std::env::var("SystemRoot").unwrap_or(r"C:\Windows".into())).join("System32").join(program)
}

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).context("no project folder")?;
    let (bin, models) = (root.join("bin"), root.join("models"));
    for d in [&bin, &models, &root.join("state"), &root.join("workspace")] {
        fs::create_dir_all(d)?;
    }

    let cargo = std::env::var_os("CARGO").unwrap_or("cargo".into());
    run(cargo, &["build", "--release", "-p", "hamza", "-p", "tools"].map(OsStr::new), root)?;
    for f in PROGRAMS.into_iter().chain(LIBRARIES) {
        fs::copy(root.join("target/release").join(f), bin.join(f))
            .with_context(|| format!("{f} could not be replaced. Say \"Hamza, turn yourself off\" first"))?;
    }
    println!("Hamza is built");

    download(&format!("{RECOGNITION}/silero_vad.onnx"), &models.join("silero_vad.onnx"))?;
    if !models.join(PARAKEET).join("tokens.txt").exists() {
        println!("speech recognition is 460 MB, this takes a while");
        let archive = models.join(format!("{PARAKEET}.tar.bz2"));
        download(&format!("{RECOGNITION}/{PARAKEET}.tar.bz2"), &archive)?;
        run(windows("tar.exe"), &["-xjf".as_ref(), archive.as_ref()], &models)?;
        fs::remove_file(archive)?;
    }
    let onnx = ["duration_predictor.onnx", "text_encoder.onnx", "vector_estimator.onnx", "vocoder.onnx", "tts.json", "unicode_indexer.json"];
    let styles = ["F1", "F2", "F3", "F4", "F5", "M1", "M2", "M3", "M4", "M5"];
    let files = onnx.iter().map(|f| format!("onnx/{f}")).chain(styles.iter().map(|s| format!("voice_styles/{s}.json")));
    for f in files.chain(["LICENSE".into()]) {
        download(&format!("{VOICE}/{f}"), &models.join("supertonic").join(&f))?;
    }
    for f in HANDS {
        let name = f.rsplit('/').next().context("no name")?;
        download(&format!("https://huggingface.co/opencv/{f}"), &models.join("hands").join(name))?;
    }
    println!("ready. Turn Hamza on with hamza.cmd");
    Ok(())
}
