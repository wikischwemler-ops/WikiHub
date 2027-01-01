//! Which version a program has. Windows only knows what a setup wrote down, so a program that
//! can be asked is asked: it has a file `wikihub.json` beside it, and `<program> --version`
//! prints its version and ends. Programs without the file are never started for this.
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// The file that says "this program can be asked".
pub const MARK: &str = "wikihub.json";
const PATIENCE: Duration = Duration::from_secs(8);

type Known = HashMap<PathBuf, (Option<SystemTime>, Option<String>)>;
static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

/// What the program itself says. Asked once for each build of it.
pub fn ask(exe: &Path) -> Option<String> {
    if !exe.parent()?.join(MARK).is_file() {
        return None;
    }
    let built = std::fs::metadata(exe).and_then(|m| m.modified()).ok();
    if let Some((_, v)) = KNOWN.lock().unwrap().get_or_insert_default().get(exe).filter(|k| k.0 == built) {
        return v.clone();
    }
    let v = run(exe);
    KNOWN.lock().unwrap().get_or_insert_default().insert(exe.into(), (built, v.clone()));
    v
}

fn run(exe: &Path) -> Option<String> {
    let mut c = Command::new(exe);
    c.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    crate::quiet(&mut c);
    let mut child = c.spawn().ok()?;
    let end = Instant::now() + PATIENCE;
    // One line fits into the pipe, so the program never waits for a reader.
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut said = String::new();
    child.stdout.take()?.take(200).read_to_string(&mut said).ok()?;
    read(&said)
}

/// "0.6.5" or "PlayCraft 0.6.5".
fn read(said: &str) -> Option<String> {
    let v = said.lines().next()?.split_whitespace().last()?.trim_start_matches(['v', 'V']);
    is_version(v).then(|| v.to_string())
}

pub fn is_version(v: &str) -> bool {
    let core = v.split(['-', '+']).next().unwrap_or_default();
    let n = core.split('.').count();
    (2..=4).contains(&n) && core.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// A program by the letters and digits of its name: "YT MPx Loader", "YT-MPx-Loader" and
/// "YT-MPx-Loader 2.3.1" are the same one.
pub fn key(name: &str) -> String {
    let mut words: Vec<&str> = name.split_whitespace().collect();
    while words.len() > 1 && words.last().is_some_and(|w| is_version(w.trim_start_matches(['v', 'V'])) || w.eq_ignore_ascii_case("version")) {
        words.pop();
    }
    words.concat().chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_a_program_says() {
        assert_eq!(read("0.6.5\r\n").as_deref(), Some("0.6.5"));
        assert_eq!(read("PlayCraft v1.2.0.3\nmore").as_deref(), Some("1.2.0.3"));
        for no in ["", "hello", "7", "1.x", "1..2", "error 5"] {
            assert_eq!(read(no), None, "{no}");
        }
    }

    #[test]
    fn the_same_program_under_other_spellings() {
        for n in ["YT MPx Loader", "YT-MPx-Loader", "yt_mpx_loader", "YT MPx Loader 2.3.1", "YT MPx Loader version 2.3.1"] {
            assert_eq!(key(n), "ytmpxloader", "{n}");
        }
        // Seen on a real computer: the name of the setup and what Windows lists.
        assert_eq!(key("Esp32LogicAnalyzer"), key("Esp32 LogicAnalyzer"));
        assert_eq!(key("CR95HF-NFC-Tool"), key("CR95HF NFC-Tool version 1.0"));
        assert_ne!(key("GitCraft Helper"), key("GitCraft"));
        assert_eq!(key("3.2"), "32");
    }

    #[test]
    fn a_program_without_the_mark_is_not_started() {
        assert_eq!(ask(&std::env::current_exe().unwrap()), None);
    }
}
