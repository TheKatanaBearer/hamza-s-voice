//! Fast multi-threaded file-name search across drives. This was src/findfile.cpp.
use chrono::{DateTime, Local};
use std::collections::VecDeque;
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::SystemTime;

/// Not worth looking into, unless given as the place to start.
const SKIP: [&str; 14] = [
    "$recycle.bin", "system volume information", "windows", "node_modules", ".git", "winsxs", "__pycache__", ".venv",
    "$windows.~bt", "windowsapps", "programdata", "appdata", "program files", "program files (x86)",
];
const DIRECTORY: u32 = 0x10;
const REPARSE_POINT: u32 = 0x400;

struct Hit {
    path: PathBuf,
    size: u64,
    time: SystemTime,
    dir: bool,
}

/// Every word must appear in the name. Newest first: date, size and path, separated by tabs.
pub fn run(most: usize, roots: Vec<PathBuf>, words: &[String]) -> Vec<String> {
    let words: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let work = Mutex::new((VecDeque::from(roots), 0usize)); // folders to do, and how many are being done
    let (ready, hits) = (Condvar::new(), Mutex::new(Vec::<Hit>::new()));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).max(4);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut w = work.lock().unwrap();
                loop {
                    w = ready.wait_while(w, |w| w.0.is_empty() && w.1 > 0).unwrap();
                    let Some(dir) = w.0.pop_front() else { return };
                    w.1 += 1;
                    drop(w);
                    let (mut below, mut found) = (vec![], vec![]);
                    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                        let Ok(m) = e.metadata() else { continue };
                        let name = e.file_name().to_string_lossy().to_lowercase();
                        let is_dir = m.file_attributes() & DIRECTORY != 0;
                        if words.iter().all(|w| name.contains(w)) {
                            let time = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                            found.push(Hit { path: e.path(), size: m.len(), time, dir: is_dir });
                        }
                        if is_dir && m.file_attributes() & REPARSE_POINT == 0 && !SKIP.contains(&name.as_str()) {
                            below.push(e.path());
                        }
                    }
                    if !found.is_empty() {
                        hits.lock().unwrap().extend(found);
                    }
                    w = work.lock().unwrap();
                    w.0.extend(below);
                    w.1 -= 1;
                    ready.notify_all();
                }
            });
        }
    });
    let mut hits = hits.into_inner().unwrap();
    hits.sort_by(|a, b| b.time.cmp(&a.time));
    let mut out: Vec<String> = hits
        .iter()
        .take(most)
        .map(|h| {
            let size = if h.dir { "<DIR>".into() } else { h.size.to_string() };
            format!("{}\t{size}\t{}", DateTime::<Local>::from(h.time).format("%Y-%m-%d"), h.path.display())
        })
        .collect();
    out.push(format!("{} match(es){}", hits.len(), if hits.len() > most { ", newest shown" } else { "" }));
    out
}
