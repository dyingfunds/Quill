//! Talks to the shell: its output goes to the terminal, or to the pictures if it is one.

use crate::pictures::{Part, Pictures, Splitter};
use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Term;
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite, Pty};
use alacritty_terminal::vte::ansi::Processor;
use polling::{Event as Ready, Events, PollMode, Poller};
use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How much to read before letting the window have a turn.
const MOST: usize = 65536;
/// How long after output to look for pictures that are gone.
const SWEEP: Duration = Duration::from_secs(1);
/// Which events are the shell's output and which its end. Fixed by alacritty_terminal.
const OUTPUT: usize = 0;
const CHILD: usize = 1;
const EIO: i32 = 5;

pub enum Msg {
    Input(Vec<u8>),
    Resize(WindowSize),
    Shutdown,
}

#[derive(Clone)]
pub struct PtySender {
    sender: Sender<Msg>,
    poller: Arc<Poller>,
}

impl PtySender {
    pub fn send(&self, msg: Msg) {
        if self.sender.send(msg).is_ok() {
            let _ = self.poller.notify();
        }
    }
}

struct Loop<T: EventListener> {
    term: Arc<FairMutex<Term<T>>>,
    pictures: Arc<Pictures>,
    events: T,
    pty: Pty,
    poller: Arc<Poller>,
    rx: Receiver<Msg>,
    parser: Processor,
    splitter: Splitter,
    waiting: VecDeque<Vec<u8>>,
    /// How much of the first one waiting has been written.
    written: usize,
    sweep_at: Option<Instant>,
    /// How long the last sweep took.
    sweep_took: Duration,
}

/// The handle gives the pty back when the thread ends, so that it is not closed before the window is.
pub fn start<T: EventListener + Send + 'static>(
    term: Arc<FairMutex<Term<T>>>, pictures: Arc<Pictures>, events: T, pty: Pty,
) -> io::Result<(PtySender, JoinHandle<Pty>)> {
    let poller = Arc::new(Poller::new()?);
    let (sender, rx) = mpsc::channel();
    let mut io = Loop {
        term,
        pictures,
        events,
        pty,
        poller: poller.clone(),
        rx,
        parser: Processor::new(),
        splitter: Splitter::default(),
        waiting: VecDeque::new(),
        written: 0,
        sweep_at: None,
        sweep_took: Duration::ZERO,
    };
    let handle = thread::Builder::new().name("pty".into()).spawn(move || {
        if let Err(e) = io.run() {
            eprintln!("quill: lost touch with the program: {e}");
            io.events.send_event(Event::Exit);
        }
        let _ = io.pty.deregister(&io.poller);
        io.pty
    })?;
    Ok((PtySender { sender, poller }, handle))
}

impl<T: EventListener> Loop<T> {
    fn run(&mut self) -> io::Result<()> {
        // Sound because it is deregistered before the pty can be dropped.
        unsafe { self.pty.register(&self.poller, Ready::readable(OUTPUT), PollMode::Level)? };
        let mut events = Events::new();
        let mut buf = vec![0; MOST];
        let mut writing = false;
        loop {
            let until = self.parser.sync_timeout().sync_timeout();
            events.clear();
            let first = [until, self.sweep_at].into_iter().flatten().min();
            match self.poller.wait(&mut events, first.map(|t| t.saturating_duration_since(Instant::now()))) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                other => other?,
            };
            // A program asked for a moment to draw in one go, and took too long.
            if until.is_some_and(|t| t <= Instant::now()) {
                self.parser.stop_sync(&mut *self.term.lock());
                self.events.send_event(Event::Wakeup);
            }
            if self.sweep_at.is_some_and(|t| t <= Instant::now()) {
                self.sweep();
            }
            while let Ok(msg) = self.rx.try_recv() {
                match msg {
                    Msg::Input(bytes) if bytes.is_empty() => {}
                    Msg::Input(bytes) => self.waiting.push_back(bytes),
                    Msg::Resize(size) => self.pty.on_resize(size),
                    Msg::Shutdown => return Ok(()),
                }
            }
            for event in events.iter() {
                if event.key == CHILD {
                    if let Some(ChildEvent::Exited(status)) = self.pty.next_child_event() {
                        if let Some(status) = status {
                            self.events.send_event(Event::ChildExit(status));
                        }
                        self.term.lock().exit();
                        self.events.send_event(Event::Wakeup);
                        return Ok(());
                    }
                } else {
                    if event.readable {
                        self.read(&mut buf)?;
                    }
                    if event.writable {
                        self.write()?;
                    }
                }
            }
            if writing == self.waiting.is_empty() {
                writing = !writing;
                let interest = if writing { Ready::all(OUTPUT) } else { Ready::readable(OUTPUT) };
                self.pty.reregister(&self.poller, interest, PollMode::Level)?;
            }
        }
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<()> {
        let mut total = 0;
        // Each piece is dealt with before reading the next, so that the program can be writing meanwhile.
        while total < MOST {
            let len = match self.pty.reader().read(buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                // The other side hung up. The child's end will follow.
                Err(e) if e.raw_os_error() == Some(EIO) => break,
                Err(e) => return Err(e),
            };
            total += len;
            let Loop { term, pictures, events, parser, splitter, .. } = self;
            feed(&buf[..len], splitter, parser, term, pictures, events);
        }
        if self.parser.sync_bytes_count() < total {
            self.events.send_event(Event::Wakeup);
        }
        if total > 0 && self.sweep_at.is_none() && self.pictures.any() {
            // A long history takes longer to look through, so it is done less often.
            self.sweep_at = Some(Instant::now() + SWEEP.max(self.sweep_took * 50));
        }
        Ok(())
    }

    fn sweep(&mut self) {
        self.sweep_at = None;
        let start = Instant::now();
        let found = self.pictures.sweep(&self.term.lock());
        self.sweep_took = start.elapsed();
        if found {
            crate::give_back_memory();
            self.events.send_event(Event::Wakeup);
        }
    }

    fn write(&mut self) -> io::Result<()> {
        while let Some(bytes) = self.waiting.front() {
            match self.pty.writer().write(&bytes[self.written..]) {
                Ok(0) => break,
                Ok(n) => self.written += n,
                Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => break,
                Err(e) if e.raw_os_error() == Some(EIO) => break,
                Err(e) => return Err(e),
            }
            if self.written == bytes.len() {
                self.waiting.pop_front();
                self.written = 0;
            }
        }
        Ok(())
    }
}

/// Text goes to the terminal and picture commands to the pictures, in the order they came.
pub fn feed<T: EventListener>(
    bytes: &[u8], splitter: &mut Splitter, parser: &mut Processor, term: &FairMutex<Term<T>>, pictures: &Pictures,
    events: &T,
) {
    splitter.split(bytes, |bytes, part| {
        // Reading a big picture takes a while, so it is done before locking the terminal.
        let ready = match part {
            Part::Text => return parser.advance(&mut *term.lock(), bytes),
            Part::Kitty => pictures.receive(bytes),
            Part::Inline => pictures.receive_inline(bytes),
        };
        let Some(ready) = ready else { return };
        let mut term = term.lock();
        // Ends whatever the command interrupted, as its first byte would have.
        parser.advance(&mut *term, b"\x1b\\");
        // Text held back to be drawn in one go still comes before the picture.
        if parser.sync_timeout().sync_timeout().is_some() {
            parser.stop_sync(&mut *term);
        }
        let reply = pictures.carry_out(ready, &mut term);
        drop(term);
        pictures.shrink();
        if let Some(reply) = reply {
            events.send_event(Event::PtyWrite(reply));
        }
    });
}
