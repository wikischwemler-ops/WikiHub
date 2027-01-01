//! WikiHub: one window for all my programs. It shows what there is, installs and updates
//! with one click and starts the programs.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod catalog;
mod fit;
mod gui;
mod local;
mod motion;
mod palette;
mod settings;
mod theme;
mod version;
mod watch;
mod work;

/// Keeps a helper program from opening a console window.
fn quiet(c: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    c.creation_flags(CREATE_NO_WINDOW);
}

/// What the command line asks for. Unknown words are left out, so the window always opens.
#[derive(Default)]
pub struct Start {
    /// Update everything that is not running right after the list is there.
    pub update_all: bool,
    pub install: Vec<String>,
    pub remove: Vec<String>,
    /// Close the window when the work is done.
    pub quit: bool,
    /// Save a picture of the window and quit.
    pub shot: Option<String>,
    pub mode: Option<String>,
    pub look: Option<String>,
    pub tab: Option<String>,
    pub notes: Option<String>,
}

fn arguments(mut args: impl Iterator<Item = String>) -> Start {
    let mut s = Start::default();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--update-all" => s.update_all = true,
            "--quit" => s.quit = true,
            "--install" => s.install.extend(args.next()),
            "--remove" => s.remove.extend(args.next()),
            "--shot" => s.shot = args.next(),
            "--mode" => s.mode = args.next(),
            "--look" => s.look = args.next(),
            "--tab" => s.tab = args.next(),
            "--notes" => s.notes = args.next(),
            _ => {}
        }
    }
    s
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--version") => {
            use std::io::Write;
            let _ = writeln!(std::io::stdout(), "{}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some("--background") => return watch::run(),
        Some("--stop") => return watch::stop(),
        _ => {}
    }
    gui::run(arguments(std::env::args().skip(1)));
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_command_line() {
        let s = super::arguments(["x", "--install", "GitCraft", "--install", "FindCraft", "--quit", "--shot"].map(String::from).into_iter());
        assert_eq!(s.install, ["GitCraft", "FindCraft"]);
        assert!(s.quit && !s.update_all && s.shot.is_none());
    }
}
