//! The clipboard, and the selection that middle-click pastes.

use arboard::{Clipboard, GetExtLinux, LinuxClipboardKind as Kind, SetExtLinux};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::Duration;
use winit::window::Window;

/// How long a program may take to hand over what it copied.
const PATIENCE: Duration = Duration::from_secs(2);

pub enum Clip {
    X11(Clipboard),
    Wayland(Worker),
}

impl Clip {
    /// On Wayland this has to exist before the key or click that copies, and must be dropped before
    /// the connection to the display is closed.
    pub fn new(window: &Window) -> Option<Clip> {
        match crate::wayland::display(window) {
            // The caller drops this while the display is still there.
            Some(display) => Some(Clip::Wayland(Worker::new(unsafe { smithay_clipboard::Clipboard::new(display) }))),
            None => Clipboard::new().ok().map(Clip::X11),
        }
    }

    pub fn store(&mut self, kind: Kind, text: String) {
        match self {
            Clip::X11(c) => drop(c.set().clipboard(kind).text(text)),
            Clip::Wayland(w) => w.store(kind, text),
        }
    }

    pub fn read(&mut self, kind: Kind) -> Option<String> {
        match self {
            Clip::X11(c) => c.get().clipboard(kind).text().ok(),
            Clip::Wayland(w) => w.read(kind),
        }
    }
}

/// What a worker works for, so that it can be tested without a display.
trait Source: Send + 'static {
    fn load(&self, kind: Kind) -> Option<String>;
    fn put(&self, kind: Kind, text: String);
}

impl Source for smithay_clipboard::Clipboard {
    fn load(&self, kind: Kind) -> Option<String> {
        if matches!(kind, Kind::Primary) { self.load_primary() } else { self.load() }.ok()
    }
    fn put(&self, kind: Kind, text: String) {
        if matches!(kind, Kind::Primary) { self.store_primary(text) } else { self.store(text) }
    }
}

enum Job {
    Store(Kind, String),
    Load(Kind, Sender<Option<String>>),
}

/// Reading waits for another program for as long as it likes, so it is done elsewhere and given up on.
pub struct Worker {
    jobs: Option<Sender<Job>>,
    thread: Option<JoinHandle<()>>,
    /// An answer that never came.
    late: Option<Receiver<Option<String>>>,
}

impl Worker {
    fn new(source: impl Source) -> Worker {
        let (jobs, todo) = channel();
        let thread = std::thread::spawn(move || {
            for job in todo {
                match job {
                    Job::Store(kind, text) => source.put(kind, text),
                    Job::Load(kind, reply) => drop(reply.send(source.load(kind))),
                }
            }
        });
        Worker { jobs: Some(jobs), thread: Some(thread), late: None }
    }

    /// Whether it is still waiting for a program that does not answer.
    fn stuck(&mut self) -> bool {
        let stuck = self.late.as_ref().is_some_and(|l| matches!(l.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        if !stuck {
            self.late = None;
        }
        stuck
    }

    fn store(&mut self, kind: Kind, text: String) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(Job::Store(kind, text));
        }
    }

    fn read(&mut self, kind: Kind) -> Option<String> {
        if self.stuck() {
            return None;
        }
        let (reply, answer) = channel();
        self.jobs.as_ref()?.send(Job::Load(kind, reply)).ok()?;
        match answer.recv_timeout(PATIENCE) {
            Ok(text) => text,
            Err(_) => {
                self.late = Some(answer);
                None
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let stuck = self.stuck();
        self.jobs = None;
        if let Some(thread) = self.thread.take().filter(|_| !stuck) {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake(Mutex<[Option<String>; 2]>, bool);

    impl Source for Fake {
        fn load(&self, kind: Kind) -> Option<String> {
            if self.1 {
                std::thread::park();
            }
            self.0.lock().unwrap()[matches!(kind, Kind::Primary) as usize].clone()
        }
        fn put(&self, kind: Kind, text: String) {
            self.0.lock().unwrap()[matches!(kind, Kind::Primary) as usize] = Some(text);
        }
    }

    #[test]
    fn the_two_clipboards_are_separate() {
        let mut w = Worker::new(Fake::default());
        assert_eq!(w.read(Kind::Clipboard), None);
        w.store(Kind::Clipboard, "a".into());
        w.store(Kind::Primary, "b".into());
        assert_eq!((w.read(Kind::Clipboard).as_deref(), w.read(Kind::Primary).as_deref()), (Some("a"), Some("b")));
    }

    #[test]
    fn a_program_that_never_answers_is_given_up_on() {
        let mut w = Worker::new(Fake(Mutex::default(), true));
        let start = std::time::Instant::now();
        assert_eq!(w.read(Kind::Clipboard), None);
        assert_eq!(w.read(Kind::Clipboard), None, "and not waited for again");
        drop(w);
        assert!(start.elapsed() < PATIENCE * 2);
    }
}
