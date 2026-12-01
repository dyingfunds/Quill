//! Quill: a black box with a shell in it.

mod app;
mod canvas;
mod cursor;
mod font;
mod input;
mod logo;
mod panel;
mod pictures;
mod place;
mod pty;
mod render;
mod settings;
mod shell;
mod splash;
mod update;

use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Term;
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::Processor;
use pictures::Pictures;
use pty::Msg;
use render::CellSize;
use app::{AppEvent, Proxy, Quill};
use settings::{Id, Settings};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use winit::event_loop::EventLoop;

const HELP: &str = "\
Quill, a small black terminal.

Usage: quill [-e COMMAND [ARGS...]]

  -e COMMAND     Run a command instead of your shell
  -h, --help     Show this
  -V, --version  Show the version

Right-click in the window to change settings.";

/// The command after -e, or an empty list for a shell.
fn arguments() -> Vec<String> {
    let mut args = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned());
    match args.next().as_deref() {
        None => vec![],
        Some("-e") => {
            let command: Vec<String> = args.collect();
            if command.is_empty() {
                fail("-e needs a command");
            }
            command
        }
        Some("-h" | "--help") => {
            println!("{HELP}");
            std::process::exit(0)
        }
        Some("-V" | "--version") => {
            println!("quill {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0)
        }
        Some(other) => fail(&format!("unknown option \"{other}\"; try --help")),
    }
}

#[cfg(target_env = "gnu")]
extern "C" {
    fn mallopt(param: i32, value: i32) -> i32;
    fn malloc_trim(pad: usize) -> i32;
}

/// Big blocks, such as pictures, go back to the system as soon as they are freed. Left to itself, glibc starts
/// keeping them after the first.
fn keep_memory_small() {
    const M_TRIM_THRESHOLD: i32 = -1;
    const M_MMAP_THRESHOLD: i32 = -3;
    #[cfg(target_env = "gnu")]
    unsafe {
        mallopt(M_MMAP_THRESHOLD, 1 << 20);
        mallopt(M_TRIM_THRESHOLD, 4 << 20);
    }
}

pub fn give_back_memory() {
    #[cfg(target_env = "gnu")]
    unsafe {
        malloc_trim(0);
    }
}

fn fail(message: &str) -> ! {
    eprintln!("quill: {message}");
    std::process::exit(2)
}

fn main() {
    let command = arguments();
    keep_memory_small();
    // Do not let programs think they are still in whatever launched us.
    for name in ["VTE_VERSION", "KONSOLE_VERSION", "KONSOLE_DBUS_SESSION", "COLORFGBG", "TERM_PROGRAM_VERSION"] {
        std::env::remove_var(name);
    }
    let config = settings::config_path();
    let settings = Settings::load(&config);

    let event_loop = match EventLoop::<AppEvent>::with_user_event().build() {
        Ok(event_loop) => event_loop,
        Err(e) => fail(&format!("could not connect to the display: {e}")),
    };
    let pending = Arc::new(AtomicBool::new(false));
    let proxy = Proxy { proxy: event_loop.create_proxy(), pending: pending.clone() };

    let fonts = font::Fonts::new(&settings);
    let places = place::Places::load(settings::state_dir());
    let (w, h) = match places.main.filter(|_| settings.on(Id::Remember)) {
        Some(p) => (p.rect.w as u32, p.rect.h as u32),
        None => (settings.int(Id::Width) as u32, settings.int(Id::Height) as u32),
    };
    let frame = app::frame(w, h, &settings);
    let size = app::grid_size(&frame, &fonts);
    let mut term = Term::new(app::term_config(&settings), &size, proxy.clone());

    // The shell starts before the window exists, so both load at the same time.
    let (options, problem) = shell::options(&settings, &command);
    if let Some(problem) = problem {
        eprintln!("quill: {problem}");
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, format!("{problem}\r\n\r\n").as_bytes());
    }
    let term = Arc::new(FairMutex::new(term));
    let pty = match tty::new(&options, app::window_size(size, &fonts), 0) {
        Ok(pty) => pty,
        Err(e) => fail(&format!("could not start the program: {e}")),
    };
    let pictures = Arc::new(Pictures::default());
    pictures.set_cell(CellSize { w: fonts.cell_w, h: fonts.cell_h });
    let (sender, _io) = match pty::start(term.clone(), pictures.clone(), proxy.clone(), pty) {
        Ok(started) => started,
        Err(e) => fail(&format!("could not talk to the program: {e}")),
    };

    let mut quill = Quill::new(settings, config, term, sender.clone(), pictures, proxy, fonts, size, places);
    let result = event_loop.run_app(&mut quill);
    // Leaving closes the pty, which is what tells the shell that the window has gone.
    sender.send(Msg::Shutdown);
    if let Err(e) = result {
        fail(&format!("the window stopped working: {e}"));
    }
}
