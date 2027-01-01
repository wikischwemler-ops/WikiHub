//! The work in the background, one thing after the other: Windows allows one setup at a time.
use crate::catalog::{Source, Tool};
use crate::local::{self, Problem};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Install or update.
    Install,
    Remove,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Waiting,
    Loading,
    Installing,
    Removing,
    Failed(Problem),
}

#[derive(Default)]
struct Inner {
    queue: VecDeque<(Tool, Kind)>,
    states: HashMap<String, State>,
    /// A thread is at work.
    busy: bool,
    /// The one being loaded shall stop.
    stop: bool,
    /// What is installed after the last job, for the window.
    installed: Option<Vec<local::Installed>>,
    /// The setup of WikiHub itself runs: this window has to go.
    leaving: bool,
}

#[derive(Clone, Default)]
pub struct Work {
    inner: Arc<Mutex<Inner>>,
    loaded: Arc<AtomicU64>,
}

impl Work {
    pub fn state(&self, name: &str) -> Option<State> {
        self.inner.lock().unwrap().states.get(name).cloned()
    }

    /// Bytes of the setup being loaded.
    pub fn loaded(&self) -> u64 {
        self.loaded.load(Relaxed)
    }

    pub fn take_installed(&self) -> Option<Vec<local::Installed>> {
        self.inner.lock().unwrap().installed.take()
    }

    pub fn leaving(&self) -> bool {
        self.inner.lock().unwrap().leaving
    }

    pub fn busy(&self) -> bool {
        self.inner.lock().unwrap().busy
    }

    /// Puts something in the queue; twice the same is done once.
    pub fn add(&self, source: &Source, tool: Tool, kind: Kind, wake: impl Fn() + Send + 'static) {
        let mut i = self.inner.lock().unwrap();
        if matches!(i.states.get(&tool.name), Some(s) if !matches!(s, State::Failed(_))) {
            return;
        }
        i.states.insert(tool.name.clone(), State::Waiting);
        i.queue.push_back((tool, kind));
        if !std::mem::replace(&mut i.busy, true) {
            let (me, source) = (self.clone(), source.clone());
            std::thread::spawn(move || me.run(&source, &wake));
        }
    }

    /// Takes something out of the queue, or stops its download. A running setup is left alone.
    pub fn cancel(&self, name: &str) {
        let mut i = self.inner.lock().unwrap();
        match i.states.get(name) {
            Some(State::Waiting) => {
                i.queue.retain(|(t, _)| t.name != name);
                i.states.remove(name);
            }
            Some(State::Loading) => i.stop = true,
            _ => {}
        }
    }

    pub fn forget(&self, name: &str) {
        let mut i = self.inner.lock().unwrap();
        if matches!(i.states.get(name), Some(State::Failed(_))) {
            i.states.remove(name);
        }
    }

    fn set(&self, name: &str, s: State) {
        self.inner.lock().unwrap().states.insert(name.into(), s);
    }

    fn run(&self, source: &Source, wake: &dyn Fn()) {
        loop {
            let (tool, kind) = {
                let mut i = self.inner.lock().unwrap();
                i.stop = false;
                let Some(next) = i.queue.pop_front() else {
                    i.busy = false;
                    break;
                };
                next
            };
            let result = match kind {
                Kind::Install => self.install(source, &tool, wake),
                Kind::Remove => {
                    self.set(&tool.name, State::Removing);
                    wake();
                    local::find(&local::all(), &tool.name).map_or(Ok(()), local::remove)
                }
            };
            let now = local::all();
            let mut i = self.inner.lock().unwrap();
            i.installed = Some(now);
            match result {
                Ok(()) | Err(Problem::Stopped) => i.states.remove(&tool.name),
                Err(p) => i.states.insert(tool.name.clone(), State::Failed(p)),
            };
            drop(i);
            wake();
        }
        wake();
    }

    fn install(&self, source: &Source, tool: &Tool, wake: &dyn Fn()) -> Result<(), Problem> {
        self.loaded.store(0, Relaxed);
        self.set(&tool.name, State::Loading);
        wake();
        let setup = local::download(source, &tool.setup, &self.loaded, &|| self.inner.lock().unwrap().stop)?;
        self.set(&tool.name, State::Installing);
        wake();
        if tool.name == crate::gui::NAME {
            crate::watch::stop();
            local::install_self(&setup)?;
            self.inner.lock().unwrap().leaving = true;
            return Ok(());
        }
        let file = local::file_of(&local::all(), &tool.name);
        let ran = local::is_running(&local::running(), &file);
        if ran {
            if let Err(p) = local::close(&file) {
                let _ = std::fs::remove_file(&setup);
                return Err(p);
            }
        }
        local::install(&setup, &tool.name, &tool.version)?;
        // What was open before the update is open again afterwards.
        if ran {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            if !local::is_running(&local::running(), &file) {
                if let Some(i) = local::find(&local::all(), &tool.name) {
                    let _ = local::start(i);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiting_one_can_be_taken_back() {
        let w = Work::default();
        // As if a thread were at work, so that nothing starts.
        w.inner.lock().unwrap().busy = true;
        let t = Tool { name: "A".into(), ..Tool::default() };
        for _ in 0..2 {
            w.add(&Source::github(), t.clone(), Kind::Install, || {});
        }
        assert_eq!(w.inner.lock().unwrap().queue.len(), 1, "once only");
        w.cancel("A");
        assert_eq!((w.state("A"), w.inner.lock().unwrap().queue.len()), (None, 0));
    }

    #[test]
    fn a_failure_is_shown_and_can_be_tried_again() {
        let w = Work::default();
        let t = Tool { name: "B".into(), ..Tool::default() };
        w.add(&Source::github(), t, Kind::Install, || {});
        while w.busy() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(w.state("B"), Some(State::Failed(Problem::NoChecksum)));
        assert!(w.take_installed().is_some());
        w.forget("B");
        assert_eq!(w.state("B"), None);
    }
}
