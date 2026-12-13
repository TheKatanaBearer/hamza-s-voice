//! Shared by Hamza and its tools: where things are, the settings, the approval hash, and talking to Windows.
pub mod disp;
pub mod win;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The folder that holds config.json, state, models and workspace. HAMZA_ROOT overrides it, for testing.
pub fn root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        if let Some(r) = std::env::var_os("HAMZA_ROOT") {
            return PathBuf::from(r);
        }
        let exe = std::env::current_exe().expect("the path of this program");
        exe.ancestors()
            .skip(1)
            .find(|d| d.join("config.json").exists() && d.join("workspace").exists())
            .unwrap_or_else(|| exe.parent().unwrap())
            .to_path_buf()
    })
}
pub fn state() -> PathBuf {
    root().join("state")
}
pub fn pending() -> PathBuf {
    state().join("pending")
}
pub fn approved() -> PathBuf {
    state().join("approved")
}
pub fn workspace() -> PathBuf {
    root().join("workspace")
}
pub fn models() -> PathBuf {
    root().join("models")
}

/// config.json, with the same defaults the assistant always had for keys that may be missing.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub model: String,
    pub effort: String,
    pub voice: String,
    pub speech_speed: f32,
    pub voice_quality: usize,
    #[serde(default = "auto")]
    pub listen_on: String,
    #[serde(default)]
    pub mic: Option<String>,
    pub mic_sensitivity: f32,
    pub noise_suppression: bool,
    pub noise_margin: f32,
    pub pause_seconds: f64,
    pub interruptible: bool,
    pub wake_word: bool,
    pub follow_up_seconds: f64,
    #[serde(default = "corner")]
    pub orb: serde_json::Value,
    #[serde(default)]
    pub camera: Option<String>,
    #[serde(default = "one")]
    pub hand_speed: f32,
}
fn one() -> f32 {
    1.0
}
fn auto() -> String {
    "auto".into()
}
fn corner() -> serde_json::Value {
    "bottom-right".into()
}
impl Config {
    pub fn load() -> Result<Config> {
        let f = root().join("config.json");
        let text = std::fs::read_to_string(&f).with_context(|| format!("cannot read {}", f.display()))?;
        serde_json::from_str(text.trim_start_matches('\u{feff}')).context("config.json is not right")
    }
    /// Where the orb sits, or None for no orb.
    pub fn orb_place(&self) -> Option<String> {
        self.orb.as_str().filter(|s| !s.is_empty()).map(String::from)
    }
}

/// An action waiting for a spoken yes, as a tool queues it and the assistant reads it.
#[derive(Serialize, Deserialize, Debug)]
pub struct Pending {
    pub description: String,
    pub tool: String,
    pub args: Vec<String>,
    pub hash: String,
}

/// Names an exact command. A yes is stored under this name, so it covers that command and nothing else.
pub fn action_hash(tool: &str, args: &[String]) -> String {
    let mut h = Sha256::new();
    h.update(tool.as_bytes());
    for a in args {
        h.update([0]);
        h.update(a.as_bytes());
    }
    hex(&h.finalize())
}
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The first `n` characters.
pub fn cut(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

/// Start programs without a console window flashing up.
pub const NO_WINDOW: u32 = 0x0800_0000;

/// Claude Code's program file.
pub fn claude_exe() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    for name in ["claude.exe", "claude.cmd"] {
        if let Some(f) = std::env::split_paths(&path).map(|d| d.join(name)).find(|f| f.is_file()) {
            return f;
        }
    }
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(r".local\bin\claude.exe")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hash_matches_the_python_and_powershell_versions() {
        // hashlib.sha256("\0".join(["system.ps1", "restart", ""]).encode()).hexdigest().upper()
        assert_eq!(action_hash("system.ps1", &["restart".into(), "".into()]), sha256_hex(b"system.ps1\0restart\0"));
        assert_eq!(sha256_hex(b"abc"), "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD");
    }
    #[test]
    fn cut_counts_characters() {
        assert_eq!(cut("موسیقی", 3), "موس");
        assert_eq!(cut("ab", 5), "ab");
    }
}
