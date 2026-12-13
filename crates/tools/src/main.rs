//! Hamza's hands: one helper per capability.   tools NAME ACTION 'ARGUMENT' ...
//! Run one without an action to see how it is used.
mod apps;
mod browser;
mod clip;
mod code;
mod files;
mod gate;
mod input;
mod media;
mod memory;
mod remind;
mod schedule;
mod screen;
mod search;
mod system;
mod tasks;
mod ui;
mod windows_by_name;

use anyhow::Result;

/// What follows the tool's name. `-Window NAME` may stand anywhere.
pub struct Args {
    pub words: Vec<String>,
    pub window: Option<String>,
}
impl Args {
    fn new(mut given: impl Iterator<Item = String>) -> Args {
        let (mut words, mut window) = (vec![], None);
        while let Some(w) = given.next() {
            if w.eq_ignore_ascii_case("-window") || w.eq_ignore_ascii_case("--window") {
                window = given.next().filter(|n| !n.is_empty());
            } else {
                words.push(w);
            }
        }
        if let Some(action) = words.first_mut() {
            *action = action.to_lowercase();
        }
        Args { words, window }
    }
    /// Word number `n`, or nothing. 0 is the action.
    pub fn at(&self, n: usize) -> &str {
        self.words.get(n).map_or("", |s| s)
    }
    pub fn action(&self) -> &str {
        self.at(0)
    }
    /// The first `n` words exactly, padded with empty ones, to name this command for the confirmation.
    pub fn exact(&self, n: usize) -> Vec<String> {
        (0..n).map(|i| self.at(i).to_string()).collect()
    }
    /// The window an approved action was meant for.
    pub fn hwnd(&self, n: usize) -> Option<isize> {
        self.at(n).parse().ok()
    }
}

/// "\n" written in an argument means a line break.
pub fn breaks(text: &str, line_break: &str) -> String {
    text.replace("\\n", line_break)
}

fn main() {
    let mut given = std::env::args().skip(1);
    let tool = given.next().unwrap_or_default().to_lowercase();
    let args = Args::new(given);
    let run: fn(&Args) -> Result<()> = match tool.as_str() {
        "apps" => apps::run,
        "browser" => browser::run,
        "clip" => clip::run,
        "code" => code::run,
        "files" => files::run,
        "input" => input::run,
        "media" => media::run,
        "memory" => memory::run,
        "remind" => remind::run,
        "schedule" => schedule::run,
        "screen" => screen::run,
        "system" => system::run,
        _ => {
            println!("usage: tools apps|browser|clip|code|files|input|media|memory|remind|schedule|screen|system <action> ...");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(&args) {
        println!("ERROR: {e:#}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn window_may_stand_anywhere() {
        let a = Args::new(["TYPE", "hello", "-Window", "Notepad", "x"].map(String::from).into_iter());
        assert_eq!((a.action(), a.at(1), a.at(2), a.at(3)), ("type", "hello", "x", ""));
        assert_eq!(a.window.as_deref(), Some("Notepad"));
    }
}
