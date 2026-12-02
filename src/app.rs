//! The window: input goes in, frames come out.

use crate::canvas::{ease_out, Canvas, Rect};
use crate::clip::Clip;
use crate::cursor::{self, Look, Motion, Shape};
use crate::font::{self, Fonts, UiFont};
use crate::input;
use crate::link::{self, Link};
use crate::logo;
use crate::panel::{self, Action, Button, Panel};
use crate::render::{CursorCell, Frame, Palette, Renderer};
use crate::settings::{self, default_value, Id, Section, Settings, Value};
use crate::place::{self, Place, Places};
use crate::screen::{Buffer, Surface};
use crate::splash::Splash;
use crate::stretch::{self, Stretch};
use crate::update::{self, Status};

mod menu;
use menu::Menu;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{ClipboardType, Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle, Rgb};
use arboard::LinuxClipboardKind;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize, Size as WindowSizeOf};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::platform::startup_notify::WindowAttributesExtStartupNotify;
use winit::platform::wayland::ActiveEventLoopExtWayland;
use winit::platform::x11::WindowAttributesExtX11;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{ActivationToken, CursorIcon, Fullscreen, Icon, ResizeDirection, Theme, Window, WindowAttributes, WindowId};

pub const TITLE: &str = "Quill";
/// How big the first window is, when there is nothing to remember.
pub const START_SIZE: (u32, u32) = (1072, 605);
const RESIZE_GRIP: f64 = 6.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// Cursor moves this soon after a key press count as typing.
const TYPING: Duration = Duration::from_millis(400);
const BELL: Duration = Duration::from_millis(180);
/// How often to scroll while selecting past the edge.
const DRAG_SCROLL: Duration = Duration::from_millis(40);
/// How long settings sit still before they are saved.
const SAVE_AFTER: Duration = Duration::from_millis(400);

/// How long a window sits still before where it is gets remembered.
const SETTLED: Duration = Duration::from_millis(500);

/// What other threads tell the window.
#[derive(Debug)]
pub enum AppEvent {
    Term(TermEvent),
    Update(Status),
}

/// Forwards terminal events to the window, collapsing floods of wakeups into one.
#[derive(Clone)]
pub struct Proxy {
    pub proxy: EventLoopProxy<AppEvent>,
    pub pending: Arc<AtomicBool>,
}

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        if matches!(event, TermEvent::Wakeup) && self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.proxy.send_event(AppEvent::Term(event));
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub fn frame(w: u32, h: u32, s: &Settings) -> Frame {
    Frame {
        w: w as usize,
        h: h as usize,
        border: s.px(Id::BorderWidth) as usize,
        padding: s.px(Id::Padding) as usize,
    }
}

pub fn grid_size(frame: &Frame, fonts: &Fonts) -> Size {
    let edge = 2 * frame.origin();
    Size {
        cols: (frame.w.saturating_sub(edge) / fonts.cell_w).clamp(2, 4000),
        rows: (frame.h.saturating_sub(edge) / fonts.cell_h).clamp(1, 4000),
    }
}

pub fn window_size(size: Size, fonts: &Fonts) -> WindowSize {
    WindowSize {
        num_lines: size.rows as u16,
        num_cols: size.cols as u16,
        cell_width: fonts.cell_w as u16,
        cell_height: fonts.cell_h as u16,
    }
}

pub fn term_config(s: &Settings) -> Config {
    let shape = [CursorShape::Beam, CursorShape::Block, CursorShape::Underline][s.int(Id::CursorShape) as usize];
    Config {
        scrolling_history: s.int(Id::Scrollback) as usize,
        default_cursor_style: CursorStyle { shape, blinking: false },
        // As usual but without the colon, so that https://a.b and file.c:12 are each one word.
        semantic_escape_chars: ",│`|\"' ()[]{}<>\t".into(),
        ..Config::default()
    }
}

pub struct Quill {
    term: Arc<FairMutex<Term<Proxy>>>,
    pty: EventLoopSender,
    pending: Arc<AtomicBool>,
    settings: Settings,
    config: PathBuf,
    /// Changed here but not saved yet, and when to save.
    unsaved: Vec<Id>,
    save_at: Option<Instant>,

    fonts: Fonts,
    ui: Option<UiFont>,
    palette: Palette,
    renderer: Renderer,
    size: Size,
    window: Option<Rc<Window>>,
    surface: Option<Surface>,
    /// The terminal alone. Everything that moves is drawn over a copy of this.
    base: Vec<u32>,
    base_size: (usize, usize),
    /// What was drawn over the base last frame, and has to be put back.
    over: Vec<Rect>,
    /// The terminal's contents may have changed.
    stale: bool,
    /// Something needs drawing.
    dirty: bool,
    /// Everything needs drawing.
    full: bool,
    /// What the X server fills new areas of the window with.
    backdrop: Option<u32>,
    stretch: Stretch,
    last_frame: Instant,
    /// When to draw next even if nothing happens, for animations.
    wake: Option<Instant>,

    cursor: Option<CursorCell>,
    motion: Motion,
    last_key: Option<Instant>,
    blink_from: Instant,
    splash: Option<Splash>,
    panel: Panel,
    menu: Option<Menu>,
    want_menu: bool,
    update: Status,
    proxy: EventLoopProxy<AppEvent>,
    places: Places,
    places_at: Option<Instant>,
    opened: Instant,
    bell: Option<Instant>,

    /// What the desktop gave us to be focused with, on Wayland.
    pub token: Option<String>,
    clipboard: Option<Clip>,
    focused: bool,
    mods: ModifiersState,
    mouse: PhysicalPosition<f64>,
    icon: Option<CursorIcon>,
    cell: (usize, usize),
    held: Option<u8>,
    selecting: bool,
    /// When to scroll next, while selecting past the edge.
    drag_at: Option<Instant>,
    /// The pointer is over the window, and the link it is on.
    hovering: bool,
    link: Option<Link>,
    last_click: Option<(Instant, (usize, usize), u8)>,
    wheel: f64,
}

impl Quill {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        settings: Settings, config: PathBuf, term: Arc<FairMutex<Term<Proxy>>>, pty: EventLoopSender,
        proxy: Proxy, fonts: Fonts, size: Size, places: Places,
    ) -> Quill {
        let now = Instant::now();
        Quill {
            term,
            pty,
            pending: proxy.pending,
            proxy: proxy.proxy,
            places,
            places_at: None,
            opened: now,
            menu: None,
            want_menu: false,
            update: Status::Idle,
            config,
            unsaved: vec![],
            save_at: None,
            fonts,
            ui: None,
            palette: Palette::new(&settings),
            renderer: Renderer::default(),
            size,
            window: None,
            surface: None,
            base: vec![],
            base_size: (0, 0),
            over: vec![],
            stale: true,
            dirty: false,
            full: true,
            backdrop: None,
            stretch: Stretch::default(),
            last_frame: now - Duration::from_millis(100),
            wake: None,
            cursor: None,
            motion: Motion::default(),
            last_key: None,
            blink_from: now,
            splash: settings.on(Id::Splash).then(Splash::new),
            panel: Panel::new(),
            bell: None,
            token: None,
            clipboard: None,
            focused: true,
            mods: ModifiersState::empty(),
            mouse: PhysicalPosition::new(0.0, 0.0),
            icon: None,
            cell: (0, 0),
            held: None,
            selecting: false,
            drag_at: None,
            hovering: false,
            link: None,
            last_click: None,
            wheel: 0.0,
            settings,
        }
    }

    pub fn shut_down(&mut self) {
        self.remember_main();
        if self.menu.is_some() {
            self.close_menu();
        }
        self.save_places();
        self.save();
        let _ = self.pty.send(Msg::Shutdown);
    }

    fn write(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.pty.send(Msg::Input(bytes.into().into()));
    }

    fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    fn window_px(&self) -> PhysicalSize<u32> {
        self.window.as_ref().map_or(PhysicalSize::new(1, 1), |w| w.inner_size())
    }

    fn frame(&self) -> Frame {
        let size = self.window_px();
        frame(size.width, size.height, &self.settings)
    }

    fn cell_size(&self) -> (usize, usize) {
        (self.fonts.cell_w, self.fonts.cell_h)
    }

    /// Fits the grid to the window, and draws everything again.
    fn resize(&mut self) {
        let size = grid_size(&self.frame(), &self.fonts);
        if size != self.size {
            self.size = size;
            fit(&mut self.term.lock(), size);
        }
        let _ = self.pty.send(Msg::Resize(window_size(size, &self.fonts)));
        self.motion.hide();
        self.redraw_all();
    }

    fn redraw_all(&mut self) {
        (self.full, self.stale, self.dirty) = (true, true, true);
    }

    fn terminal_changed(&mut self) {
        (self.stale, self.dirty) = (true, true);
    }

    // ---- remembering the window ----

    fn remember_main(&mut self) {
        // A window that has only just opened may not have been put anywhere yet.
        if let Some(window) = self.window.as_ref().filter(|_| self.opened.elapsed() > SETTLED) {
            remember(window, &mut self.places.main);
        }
    }

    fn save_places(&mut self) {
        self.places_at = None;
        if let Err(e) = self.places.save() {
            eprintln!("quill: could not remember the window: {e}");
        }
    }

    // ---- settings ----

    fn set(&mut self, id: Id, value: Value) {
        let ids = self.settings.set(id, value);
        self.apply(&ids);
    }

    fn apply(&mut self, ids: &[Id]) {
        if ids.is_empty() {
            return;
        }
        let touched = |section: Section| ids.iter().any(|id| settings::def(*id).section == section);
        if touched(Section::Text) {
            self.fonts.update(&self.settings);
            self.resize();
        }
        for id in ids {
            match id {
                Id::Padding | Id::BorderWidth => self.resize(),
                Id::CursorShape | Id::Scrollback => {
                    let config = term_config(&self.settings);
                    self.term.lock().set_options(config);
                }
                Id::Opacity => self.apply_opacity(),
                Id::TitleBar => {
                    if let Some(w) = &self.window {
                        w.set_decorations(self.settings.on(Id::TitleBar));
                    }
                }
                _ => {}
            }
        }
        self.palette = Palette::new(&self.settings);
        self.apply_backdrop();
        for id in ids {
            if !self.unsaved.contains(id) {
                self.unsaved.push(*id);
            }
        }
        self.save_at = Some(Instant::now() + SAVE_AFTER);
        self.redraw_all();
    }

    /// winit has no call for this, so ask the compositor directly.
    fn apply_opacity(&mut self) {
        let Some(window) = &self.window else { return };
        if let Some(Surface::Wayland(surface)) = &mut self.surface {
            let alpha = (self.settings.int(Id::Opacity) * 255 + 50) / 100;
            surface.set_alpha(alpha as u32);
            window.set_transparent(alpha < 255);
            return;
        }
        let Some(id) = x11_id(window) else { return };
        let value = (self.settings.int(Id::Opacity) as u64 * u32::MAX as u64 / 100) as u32;
        let set = || -> Result<(), Box<dyn std::error::Error>> {
            use x11rb::connection::Connection;
            use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
            use x11rb::wrapper::ConnectionExt as _;
            let (conn, _) = x11rb::connect(None)?;
            let atom = conn.intern_atom(false, b"_NET_WM_WINDOW_OPACITY")?.reply()?.atom;
            conn.change_property32(PropMode::REPLACE, id, atom, AtomEnum::CARDINAL, &[value])?.check()?;
            conn.flush()?;
            Ok(())
        };
        if let Err(e) = set() {
            eprintln!("quill: could not change the opacity: {e}");
        }
    }

    /// Has new areas of the window match the theme until they are drawn.
    fn apply_backdrop(&mut self) {
        let color = self.settings.color(Id::Background);
        if let Some(window) = self.window.as_ref().filter(|_| self.backdrop != Some(color)) {
            backdrop(window, color);
            self.backdrop = Some(color);
        }
    }

    fn save(&mut self) {
        self.save_at = None;
        if self.unsaved.is_empty() {
            return;
        }
        let ids = std::mem::take(&mut self.unsaved);
        if let Err(e) = self.settings.save(&self.config, &ids) {
            eprintln!("quill: could not save settings: {e}");
            self.panel.say(format!("Your settings could not be saved: {e}"), Instant::now());
            self.unsaved = ids;
            self.dirty = true;
        }
    }

    // ---- drawing ----

    fn draw(&mut self) {
        let Some(window) = self.window.clone() else { return };
        let PhysicalSize { width, height } = window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) else { return };
        let frame = frame(width, height, &self.settings);
        let now = Instant::now();
        self.dirty = false;
        self.wake = None;
        if self.base_size != (frame.w, frame.h) {
            self.base_size = (frame.w, frame.h);
            self.base.clear();
            self.base.resize(frame.w * frame.h, 0);
            self.full = true;
        }

        // Bring the base up to date.
        let mut areas = vec![];
        if self.stale || self.full {
            self.stale = false;
            self.pending.store(false, Ordering::Release);
            if self.full {
                self.renderer.forget();
            }
            self.cursor = self.renderer.snapshot(&mut self.term.lock(), &self.palette);
            let border = self.settings.color(Id::Border);
            areas = self.renderer.paint(&mut self.base, &frame, &mut self.fonts, &self.palette, border, self.full);
            // The text under the pointer may be something else now. Looking for new links waits for a move.
            if self.link.is_some() {
                self.link = self.find_link();
            }
        }

        let Some(surface) = &mut self.surface else { return };
        let Some(mut buf) = surface.buffer(w, h) else { return };
        let whole = Rect::new(0, 0, width as i32, height as i32);
        if self.full || buf.age() == 0 {
            areas = vec![whole];
        }
        areas.append(&mut self.over);
        for r in &mut areas {
            // The window may have shrunk since the last frame.
            *r = r.intersect(whole);
            put_back(&mut buf, &self.base, frame.w, *r);
        }

        // Then everything that moves goes on top.
        let mut wakes: Vec<Instant> = vec![];
        let tick = now + Duration::from_micros(1_000_000 / self.settings.fps() as u64);
        let mut canvas = Canvas::new(&mut buf, frame.w, frame.h);
        let s = &self.settings;
        let cell = (self.fonts.cell_w, self.fonts.cell_h);
        let nib = self.cursor.map(|c| {
            let o = frame.origin();
            ((o + c.col * cell.0) as f32, (o + (c.row + 1) * cell.1) as f32)
        });

        if let Some(link) = self.link.as_ref().filter(|_| self.splash.is_none()) {
            let (o, ink) = (frame.origin(), s.color(Id::Foreground));
            for (row, first, last) in &link.cells {
                let y = o + row * cell.1 + self.fonts.underline;
                let r = Rect::new((o + first * cell.0) as i32, y as i32, ((last - first) * cell.0) as i32, self.fonts.stroke as i32);
                canvas.clipped(frame.inside(), |c| c.fill(r, ink));
                self.over.push(r.intersect(frame.inside()));
            }
            // Where it goes, when the text does not say.
            if link.hidden {
                let ui = self.ui.get_or_insert_with(UiFont::new);
                let inside = frame.inside();
                let (pad, high, px) = (s.scaled(8), s.scaled(22), 12.0 * s.scale);
                let text = ui.fit(&link.url, px, false, inside.w - 2 * pad);
                let bar = Rect::new(inside.x, inside.bottom() - high, ui.width(&text, px, false) + 2 * pad, high).intersect(inside);
                canvas.clipped(inside, |c| {
                    c.fill(bar, ink);
                    ui.draw(c, &text, bar.x + pad, bar.bottom() - s.scaled(7), px, false, s.color(Id::Background), 255);
                });
                self.over.push(bar);
            }
        }

        if let Some(c) = self.cursor {
            let o = frame.origin();
            let (x, y) = ((o + c.col * cell.0) as f32, (o + c.row * cell.1) as f32);
            let mut shape = match c.shape {
                CursorShape::Block => Shape::Block,
                CursorShape::Underline => Shape::Underline,
                CursorShape::HollowBlock => Shape::Hollow,
                _ => Shape::Beam,
            };
            let cell = (cell.0 * (1 + c.wide as usize), cell.1);
            let size = s.px(Id::CursorSize);
            let half = cursor::half(shape, cell, size);
            let typing = self.last_key.is_some_and(|t| now.saturating_duration_since(t) < TYPING);
            let animate = self.splash.is_none() && (typing || s.int(Id::TrailWhen) == 1);
            let was = self.motion.pos();
            self.motion.go(x, y, half, animate, s, now);
            if self.motion.step(half, s, now) {
                wakes.push(tick);
            }
            if was != self.motion.pos() && was.is_some() {
                self.blink_from = now;
            }
            let inside = frame.inside();
            canvas.clipped(inside, |canvas| {
                if s.on(Id::Trail) {
                    self.over.push(self.motion.trail.draw(canvas, &Look::new(s, half), now));
                }
                // Changing settings counts, so that they can be seen at work.
                let focused = self.focused || self.menu.as_ref().is_some_and(|m| m.focused);
                if !focused && s.on(Id::Hollow) {
                    shape = Shape::Hollow;
                }
                // A cursor that is not listening does not flash.
                let (alpha, next) = match focused {
                    true => cursor::blink(s, now.saturating_duration_since(self.blink_from)),
                    false => (1.0, None),
                };
                wakes.extend(next.map(|n| now + n));
                if let Some((x, y)) = self.motion.pos() {
                    let r = cursor::shape_rect(shape, x, y, cell, size);
                    cursor::draw(canvas, &self.base, shape, r, s, alpha);
                    self.over.push(r.intersect(inside));
                }
            });
        } else {
            self.motion.hide();
            self.motion.trail.clear();
        }

        let border = s.px(Id::BorderWidth);
        if border > 0 && self.stretch.active() {
            let around = s.color(Id::Background);
            self.over.extend(stretch::inset(&mut canvas, frame.w as i32, frame.h as i32, border, s.color(Id::Border), around));
        }

        if let Some(at) = self.bell {
            let left = 1.0 - ease_out(now.saturating_duration_since(at).as_secs_f32() / BELL.as_secs_f32());
            if left > 0.0 {
                let ink = s.color(Id::Foreground);
                let all = Rect::new(0, 0, frame.w as i32, frame.h as i32);
                for i in 0..s.scaled(4) {
                    canvas.outline(all.inset(i), 0, ink, (left * 255.0) as u32);
                }
                self.over.push(all);
                wakes.push(tick);
            } else {
                self.bell = None;
            }
        }

        if let Some(splash) = &mut self.splash {
            let changed: Vec<Rect> = areas.iter().chain(&self.over).copied().collect();
            if let Some(r) = splash.draw(&mut canvas, &self.base, &frame, s, nib, &changed, now) {
                wakes.push(tick);
                self.over.push(r.intersect(frame.inside()));
            } else {
                // What it left behind goes away with a fresh copy of everything.
                self.splash = None;
                self.blink_from = now;
                wakes.push(now);
                self.over.push(frame.inside());
            }
        }

        self.over.retain(|r| !r.empty());
        let rects = merge(areas.iter().chain(&self.over).map(|r| r.intersect(whole)));
        if !rects.is_empty() {
            let wayland = matches!(buf, Buffer::Wayland(_));
            match buf.present(&rects) {
                Ok(()) => self.full = false,
                Err(_) => {
                    self.full = true;
                    // The desktop is not done with the frames before this one. Nothing says when it is.
                    if wayland {
                        wakes.push(tick);
                    }
                }
            }
        }
        self.last_frame = now;
        self.wake = wakes.into_iter().min();
    }

    // ---- clipboard ----

    fn clipboard(&mut self) -> Option<&mut Clip> {
        if self.clipboard.is_none() {
            self.clipboard = self.window.as_ref().and_then(|w| Clip::new(w));
        }
        self.clipboard.as_mut()
    }

    fn store(&mut self, kind: LinuxClipboardKind, text: String) {
        if let Some(c) = self.clipboard() {
            c.store(kind, text);
        }
    }

    fn read(&mut self, kind: LinuxClipboardKind) -> Option<String> {
        self.clipboard()?.read(kind).filter(|t| !t.is_empty())
    }

    fn copy_selection(&mut self, kind: LinuxClipboardKind) -> bool {
        let text = self.term.lock().selection_to_string().filter(|t| !t.is_empty());
        let found = text.is_some();
        if let Some(text) = text {
            self.store(kind, text);
        }
        found
    }

    fn paste(&mut self, kind: LinuxClipboardKind) {
        if let Some(text) = self.read(kind) {
            let mode = self.mode();
            self.to_bottom();
            self.write(input::encode_paste(&text, mode));
            self.last_key = Some(Instant::now());
        }
    }

    fn to_bottom(&mut self) {
        let mut term = self.term.lock();
        term.selection = None;
        if term.grid().display_offset() != 0 {
            term.scroll_display(Scroll::Bottom);
        }
        drop(term);
        self.terminal_changed();
    }

    // ---- the menu ----

    fn act(&mut self, actions: Vec<Action>) {
        self.dirty = true;
        if let Some(m) = &mut self.menu {
            m.dirty = true;
        }
        for action in actions {
            match action {
                Action::Changed(ids) => {
                    if ids.iter().any(|id| settings::for_new_windows(*id)) {
                        self.panel.say("Open a new window to see this.".into(), Instant::now());
                    }
                    self.apply(&ids)
                }
                Action::Close => self.close_menu(),
                Action::CopyText(text) => self.store(LinuxClipboardKind::Clipboard, text),
                Action::PasteText => {
                    if let Some(text) = self.read(LinuxClipboardKind::Clipboard) {
                        let actions = self.panel.paste(&mut self.settings, &text);
                        self.act(actions);
                    }
                }
                Action::Move => {
                    if let Some(m) = &self.menu {
                        let _ = m.window.drag_window();
                    }
                }
                Action::Press(button) => self.press(button),
            }
        }
    }

    fn press(&mut self, button: Button) {
        let now = Instant::now();
        match button {
            Button::CheckUpdates => self.check_updates(false),
            Button::InstallUpdate => self.install_update(),
            Button::PlayOpening => self.splash = Some(Splash::new()),
            Button::OpenConfig => {
                // Make sure there is something to open.
                self.save();
                let made = if self.config.exists() { Ok(()) } else { self.settings.save(&self.config, &[]) };
                let opened = made.and_then(|()| std::process::Command::new("xdg-open").arg(&self.config).spawn());
                match opened {
                    Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
                    Err(e) => self.panel.say(format!("The config file could not be opened: {e}"), now),
                }
            }
            Button::ResetAll => {}
        }
    }

    // ---- keyboard ----

    fn on_key(&mut self, event: KeyEvent) {
        if event.state != ElementState::Pressed {
            return;
        }
        let modifier = matches!(
            event.logical_key,
            Key::Named(
                NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Super | NamedKey::AltGraph
                    | NamedKey::CapsLock | NamedKey::NumLock | NamedKey::Meta | NamedKey::Hyper
            )
        );
        if modifier {
            return;
        }
        if self.splash.take().is_some() {
            self.redraw_all();
        }
        let (ctrl, shift) = (self.mods.control_key(), self.mods.shift_key());
        if ctrl {
            if let Key::Character(c) = &event.logical_key {
                match c.as_str() {
                    "," | "<" => {
                        self.want_menu = true;
                        return;
                    }
                    "+" | "=" => return self.zoom(1),
                    "-" => return self.zoom(-1),
                    "0" if !shift => return self.zoom(0),
                    _ => {}
                }
            }
        }
        if event.logical_key == Key::Named(NamedKey::F11) && self.mods.is_empty() {
            if let Some(w) = &self.window {
                let on = w.fullscreen().is_some();
                w.set_fullscreen((!on).then_some(Fullscreen::Borderless(None)));
            }
            return;
        }
        if ctrl && shift {
            if let Key::Character(c) = &event.logical_key {
                match c.to_lowercase().as_str() {
                    "c" => {
                        self.copy_selection(LinuxClipboardKind::Clipboard);
                        return;
                    }
                    "v" => return self.paste(LinuxClipboardKind::Clipboard),
                    _ => {}
                }
            }
        }
        if shift && !ctrl {
            let scroll = match event.logical_key {
                Key::Named(NamedKey::PageUp) => Some(Scroll::PageUp),
                Key::Named(NamedKey::PageDown) => Some(Scroll::PageDown),
                Key::Named(NamedKey::Insert) => return self.paste(LinuxClipboardKind::Primary),
                _ => None,
            };
            if let Some(scroll) = scroll {
                self.term.lock().scroll_display(scroll);
                return self.terminal_changed();
            }
        }
        let mode = self.mode();
        let text = event.text_with_all_modifiers();
        if let Some(bytes) = input::encode_key(&event.logical_key, text, self.mods, mode) {
            self.to_bottom();
            self.write(bytes);
            let now = Instant::now();
            self.last_key = Some(now);
            self.blink_from = now;
        }
    }

    fn zoom(&mut self, by: i32) {
        let size = match by {
            0 => default_value(Id::FontSize),
            _ => Value::Int(self.settings.int(Id::FontSize) + by),
        };
        self.set(Id::FontSize, size);
    }

    // ---- mouse ----

    fn edge(&self) -> Option<ResizeDirection> {
        let window = self.window.as_ref()?;
        if self.settings.on(Id::TitleBar) || window.fullscreen().is_some() || window.is_maximized() {
            return None;
        }
        edge_at(self.mouse, window.inner_size(), self.settings.scale)
    }

    /// The strip along the top works as an invisible title bar, even with no padding.
    fn on_drag_strip(&self) -> bool {
        let strip = self.frame().origin().max(self.settings.scaled(10) as usize) as f64;
        self.mouse.y < strip && !self.settings.on(Id::TitleBar)
    }

    fn cell_at(&self) -> (usize, usize) {
        let edge = self.frame().origin() as f64;
        let at = |v: f64, size: usize, max: usize| (((v - edge).max(0.0) / size as f64) as usize).min(max - 1);
        (
            at(self.mouse.x, self.fonts.cell_w, self.size.cols),
            at(self.mouse.y, self.fonts.cell_h, self.size.rows),
        )
    }

    fn side(&self) -> Side {
        let left = self.frame().origin() + self.cell_at().0 * self.fonts.cell_w;
        if self.mouse.x - left as f64 > self.fonts.cell_w as f64 / 2.0 { Side::Right } else { Side::Left }
    }

    /// Whether the program wants the mouse. Holding shift always selects text.
    fn reports_mouse(&self, mode: TermMode) -> bool {
        mode.intersects(TermMode::MOUSE_MODE) && !self.mods.shift_key()
    }

    fn report(&self, button: u8, pressed: bool, mode: TermMode) {
        let (col, row) = self.cell_at();
        if let Some(bytes) = input::encode_mouse(button, pressed, col, row, self.mods, mode) {
            self.write(bytes);
        }
    }

    fn on_button(&mut self, state: ElementState, button: MouseButton) {
        let code = match button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            _ => return,
        };
        let pressed = state == ElementState::Pressed;
        if pressed && self.splash.take().is_some() {
            self.redraw_all();
        }
        let mode = self.mode();
        // A release goes wherever its press went.
        if !pressed {
            if self.held == Some(code) {
                self.held = None;
                self.report(code, false, mode);
            } else if code == 0 && self.selecting {
                self.selecting = false;
                self.drag_at = None;
                self.copy_selection(LinuxClipboardKind::Primary);
                if self.settings.on(Id::CopyOnSelect) {
                    self.copy_selection(LinuxClipboardKind::Clipboard);
                }
            }
            self.dirty = true;
            return;
        }
        if code == 0 {
            let window = self.window.clone().unwrap();
            if let Some(edge) = self.edge() {
                if !on_wayland(&window) {
                    // Drawn now, since the desktop may use this picture from the first moment.
                    self.stretch.start(Instant::now());
                    self.draw();
                }
                let _ = window.drag_resize_window(edge);
                return;
            }
        }
        let reports = self.reports_mouse(mode);
        if code == 2 {
            self.want_menu = true;
            return;
        }
        if code == 0 && self.on_drag_strip() {
            let _ = self.window.clone().unwrap().drag_window();
            return;
        }
        if code == 0 && !reports && self.mods.control_key() {
            if let Some(link) = self.find_link() {
                return link::open(&link.url);
            }
        }
        if reports {
            self.held = Some(code);
            return self.report(code, true, mode);
        }
        match code {
            0 => self.start_selection(),
            1 if self.settings.on(Id::MiddlePaste) => self.paste(LinuxClipboardKind::Primary),
            _ => {}
        }
    }

    fn start_selection(&mut self) {
        let cell = self.cell_at();
        let now = Instant::now();
        let count = match self.last_click {
            Some((at, c, n)) if c == cell && now - at < DOUBLE_CLICK => n % 3 + 1,
            _ => 1,
        };
        self.last_click = Some((now, cell, count));
        let kind = match count {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        let side = self.side();
        let mut term = self.term.lock();
        let point = Point::new(Line(cell.1 as i32 - term.grid().display_offset() as i32), Column(cell.0));
        term.selection = Some(Selection::new(kind, point, side));
        if count == 2 {
            drop_last_colon(&mut term);
        }
        drop(term);
        self.selecting = true;
        self.terminal_changed();
    }

    fn extend_selection(&mut self) {
        let (cell, side) = (self.cell_at(), self.side());
        let mut term = self.term.lock();
        let point = Point::new(Line(cell.1 as i32 - term.grid().display_offset() as i32), Column(cell.0));
        if let Some(selection) = &mut term.selection {
            selection.update(point, side);
        }
        drop(term);
        self.terminal_changed();
    }

    fn scroll_selection(&mut self, now: Instant) {
        self.drag_at = None;
        let way = drag_scroll(self.mouse.y, self.window_px().height as f64, self.frame().origin() as f64);
        if !self.selecting || way == 0 {
            return;
        }
        self.drag_at = Some(now + DRAG_SCROLL);
        let mut term = self.term.lock();
        let before = term.grid().display_offset();
        term.scroll_display(Scroll::Delta(way));
        let moved = term.grid().display_offset() != before;
        drop(term);
        if moved {
            self.extend_selection();
        }
    }

    /// The link under the pointer. Programs that use the mouse get it first; shift takes it back.
    fn find_link(&self) -> Option<Link> {
        if !self.hovering || self.selecting || self.splash.is_some() || self.edge().is_some() || self.on_drag_strip() {
            return None;
        }
        let o = self.frame().origin() as f64;
        let (x, y) = (self.mouse.x - o, self.mouse.y - o);
        let (w, h) = (self.size.cols * self.fonts.cell_w, self.size.rows * self.fonts.cell_h);
        if x < 0.0 || y < 0.0 || x >= w as f64 || y >= h as f64 || self.reports_mouse(self.mode()) {
            return None;
        }
        let cell = self.cell_at();
        let term = self.term.lock();
        let point = Point::new(Line(cell.1 as i32 - term.grid().display_offset() as i32), Column(cell.0));
        link::at(&term, point)
    }

    /// Looks for a link again, after the pointer, the keys held or the text changed.
    fn point(&mut self) {
        let link = self.find_link();
        if link != self.link {
            self.link = link;
            self.dirty = true;
        }
        if !self.hovering {
            return;
        }
        let icon = match self.edge() {
            Some(edge) if !self.selecting => edge.into(),
            _ if self.on_drag_strip() => CursorIcon::Default,
            _ if self.link.is_some() && self.mods.control_key() => CursorIcon::Pointer,
            _ => CursorIcon::Text,
        };
        self.set_icon(icon);
    }

    fn set_icon(&mut self, icon: CursorIcon) {
        if self.icon != Some(icon) {
            self.icon = Some(icon);
            if let Some(w) = &self.window {
                w.set_cursor(icon);
            }
        }
    }

    fn on_move(&mut self, position: PhysicalPosition<f64>) {
        if self.stretch.pointer(Instant::now()) {
            self.dirty = true;
        }
        self.mouse = position;
        self.hovering = true;
        let cell = self.cell_at();
        if self.selecting {
            self.extend_selection();
            let way = drag_scroll(position.y, self.window_px().height as f64, self.frame().origin() as f64);
            self.drag_at = match way {
                0 => None,
                _ => self.drag_at.or(Some(Instant::now())),
            };
        } else if cell != self.cell {
            let mode = self.mode();
            let wanted = mode.contains(TermMode::MOUSE_MOTION)
                || (mode.contains(TermMode::MOUSE_DRAG) && self.held.is_some());
            if wanted && self.reports_mouse(mode) {
                self.report(32 + self.held.unwrap_or(3), true, mode);
            }
        }
        self.cell = cell;
        self.point();
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        let speed = self.settings.int(Id::ScrollSpeed) as f64;
        let notches = match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64,
            MouseScrollDelta::PixelDelta(p) => p.y / self.fonts.cell_h as f64 / speed,
        };
        self.wheel += notches * speed;
        let lines = self.wheel.trunc() as i32;
        self.wheel -= lines as f64;
        if lines == 0 {
            return;
        }
        let mode = self.mode();
        if self.reports_mouse(mode) {
            for _ in 0..(lines.unsigned_abs().div_ceil(speed as u32)) {
                self.report(if lines > 0 { 64 } else { 65 }, true, mode);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !self.mods.shift_key() {
            let arrow: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.write(arrow.repeat(lines.unsigned_abs() as usize));
        } else {
            self.term.lock().scroll_display(Scroll::Delta(lines));
            self.terminal_changed();
        }
    }
}

/// Resizes the terminal. When narrowing wraps a line, the top of the screen is pushed into the history, even
/// with empty space below: a prompt alone on the top line would vanish, and output would jump up. As many lines
/// come back as there is room for, by taking the empty rows away and adding them again, which pulls lines back.
/// The cursor is followed with a mark, since the terminal loses count when it goes above the top.
fn fit<T: EventListener>(term: &mut Term<T>, size: Size) {
    if term.mode().contains(TermMode::ALT_SCREEN) {
        return term.resize(size);
    }
    let before = term.grid().history_size();
    let marked = !term.grid().cursor.input_needs_wrap;
    let at = term.grid().cursor.point;
    let under = term.grid()[at].c;
    if marked {
        term.grid_mut()[at].c = MARK;
    }
    term.resize(size);
    let pushed = term.grid().history_size().saturating_sub(before);
    let mark = find_mark(term, size);
    let grid = term.grid();
    let blank = |line: usize| (0..size.cols).all(|col| grid[Line(line as i32)][Column(col)].c == ' ');
    let below = mark.map_or(0, |p| p.line.0 as usize + 1);
    let free = (below..size.rows).rev().take_while(|line| blank(*line)).count();
    let back = pushed.min(free);
    if back > 0 {
        term.resize(Size { rows: size.rows - back, ..size });
        term.resize(size);
    }
    if !marked {
        return;
    }
    match find_mark(term, size) {
        Some(p) => {
            term.grid_mut()[p].c = under;
            term.grid_mut().cursor.point = p;
        }
        // Gone into the history, along with the line it was on.
        None => {
            let history = term.grid().history_size() as i32;
            for line in -history..0 {
                for col in 0..size.cols {
                    let cell = &mut term.grid_mut()[Line(line)][Column(col)];
                    if cell.c == MARK {
                        cell.c = under;
                    }
                }
            }
        }
    }
}

/// Never typed by anyone, and as wide as one cell.
const MARK: char = '\u{10fffd}';

fn find_mark<T: EventListener>(term: &Term<T>, size: Size) -> Option<Point> {
    let grid = term.grid();
    (0..size.rows as i32).flat_map(|l| (0..size.cols).map(move |c| Point::new(Line(l), Column(c)))).find(|p| grid[*p].c == MARK)
}

/// "error:" is the word "error".
fn drop_last_colon<T: EventListener>(term: &mut Term<T>) {
    let Some(range) = term.selection.as_ref().and_then(|s| s.to_range(term)) else { return };
    let end = range.end;
    if term.grid()[end].c == ':' && end.column > 0 && range.start < end {
        let mut word = Selection::new(SelectionType::Simple, range.start, Side::Left);
        word.update(Point::new(end.line, end.column - 1), Side::Right);
        term.selection = Some(word);
    }
}

/// Which way to scroll while selecting, with the pointer at this height: 1 is back in time.
/// `edge` is how much space there is around the text.
fn drag_scroll(y: f64, height: f64, edge: f64) -> i32 {
    let near = (edge / 2.0).max(1.0);
    if y < near { 1 } else if y >= height - near { -1 } else { 0 }
}

/// The edge of a window this size that the pointer is on.
fn edge_at(mouse: PhysicalPosition<f64>, size: PhysicalSize<u32>, scale: f32) -> Option<ResizeDirection> {
    let grip = RESIZE_GRIP * scale as f64;
    let (x, y) = (mouse.x, mouse.y);
    let (n, s) = (y < grip, y >= size.height as f64 - grip);
    let (w, e) = (x < grip, x >= size.width as f64 - grip);
    Some(match (n, s, w, e) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::North,
        (_, true, ..) => ResizeDirection::South,
        (_, _, true, _) => ResizeDirection::West,
        (_, _, _, true) => ResizeDirection::East,
        _ => return None,
    })
}

fn rect_of(window: &Window) -> Option<Rect> {
    let (at, size) = (window.outer_position().ok()?, window.inner_size());
    Some(Rect::new(at.x, at.y, size.width as i32, size.height as i32))
}

/// Notes where a window is. While it fills the screen, where it was before is kept.
fn remember(window: &Window, place: &mut Option<Place>) {
    if window.is_minimized() == Some(true) || window.fullscreen().is_some() {
        return;
    }
    let maximized = window.is_maximized();
    match place {
        Some(p) if maximized => p.maximized = true,
        _ if on_wayland(window) => {
            let size = window.inner_size().to_logical::<f64>(window.scale_factor());
            let (w, h) = (size.width.round() as i32, size.height.round() as i32);
            *place = Some(Place { rect: keep_place(*place, w, h), maximized });
        }
        _ => *place = rect_of(window).map(|rect| Place { rect, maximized }),
    }
}

/// Wayland does not say where a window is, so whatever X11 last remembered stays.
fn keep_place(old: Option<Place>, w: i32, h: i32) -> Rect {
    let (x, y) = old.map_or((0, 0), |p| (p.rect.x, p.rect.y));
    Rect::new(x, y, w, h)
}

fn on_wayland(window: &Window) -> bool {
    crate::wayland::display(window).is_some()
}

/// How much bigger things have to be on this window's screen. X11 does not do this.
fn scale_of(window: &Window) -> f32 {
    if on_wayland(window) { (window.scale_factor() as f32).clamp(0.5, 8.0) } else { 1.0 }
}

/// A window's size, which Wayland counts before the screen's scale.
fn size_of(el: &ActiveEventLoop, w: u32, h: u32) -> WindowSizeOf {
    if el.is_wayland() { LogicalSize::new(w, h).into() } else { PhysicalSize::new(w, h).into() }
}

/// Where title bars are up to us, the look of Quill's. Choosing here also saves asking the desktop.
fn themed(el: &ActiveEventLoop, attrs: WindowAttributes) -> WindowAttributes {
    if el.is_wayland() { attrs.with_theme(Some(Theme::Dark)) } else { attrs }
}

fn x11_id(window: &Window) -> Option<u32> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(h) => Some(h.window as u32),
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    }
}

/// When a window grows, X11 shows the new part before it can be drawn, with whatever was there unless told a
/// color. Wayland never shows half a frame.
fn backdrop(window: &Window, color: u32) {
    let Some(id) = x11_id(window) else { return };
    let set = || -> Result<(), Box<dyn std::error::Error>> {
        use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt, Gravity};
        let (conn, _) = x11rb::connect(None)?;
        // What was drawn stays where it is, or all of it would blink.
        let look = ChangeWindowAttributesAux::new().background_pixel(color).bit_gravity(Gravity::NORTH_WEST);
        conn.change_window_attributes(id, &look)?.check()?;
        Ok(())
    };
    if let Err(e) = set() {
        eprintln!("quill: could not set the window's background: {e}");
    }
}

pub fn screens(el: &ActiveEventLoop) -> Vec<Rect> {
    let found: Vec<Rect> = el
        .available_monitors()
        .map(|m| Rect::new(m.position().x, m.position().y, m.size().width as i32, m.size().height as i32))
        .filter(|r| !r.empty())
        .collect();
    if !found.is_empty() {
        return found;
    }
    // Virtual machines and remote desktops do not always list any monitors.
    if el.is_wayland() {
        return vec![];
    }
    use x11rb::connection::Connection;
    x11rb::connect(None)
        .ok()
        .and_then(|(conn, n)| {
            let root = conn.setup().roots.get(n)?;
            Some(Rect::new(0, 0, root.width_in_pixels as i32, root.height_in_pixels as i32))
        })
        .into_iter()
        .collect()
}

/// Copies an area of one picture to another of the same size. Nothing, if it is empty: that can be off the
/// end, such as what was drawn at the right edge of a window that has since shrunk.
fn put_back(to: &mut [u32], from: &[u32], w: usize, r: Rect) {
    if r.empty() {
        return;
    }
    for y in r.y as usize..r.bottom() as usize {
        let row = y * w + r.x as usize..y * w + r.right() as usize;
        to[row.clone()].copy_from_slice(&from[row]);
    }
}

/// Joins overlapping areas, so that nothing is sent to the screen twice.
fn merge(areas: impl Iterator<Item = Rect>) -> Vec<Rect> {
    let mut out: Vec<Rect> = vec![];
    for mut r in areas.filter(|r| !r.empty()) {
        while let Some(i) = out.iter().position(|o| !o.intersect(r).empty()) {
            r = r.union(out.swap_remove(i));
        }
        out.push(r);
    }
    out
}

impl ApplicationHandler<AppEvent> for Quill {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let s = &self.settings;
        let size = size_of(el, START_SIZE.0, START_SIZE.1);
        let remembered = self.places.main.filter(|_| s.on(Id::Remember));
        let mut attrs = themed(el, Window::default_attributes())
            .with_title(TITLE)
            .with_name("quill", "quill")
            .with_window_icon(Icon::from_rgba(logo::icon(64), 64, 64).ok())
            .with_decorations(s.on(Id::TitleBar))
            .with_min_inner_size(size_of(el, 320, 200))
            .with_inner_size(size);
        if let Some(p) = remembered {
            // Wayland keeps windows on the screen by itself.
            let r = if el.is_wayland() { p.rect } else { place::fit(p.rect, &screens(el)) };
            attrs = attrs.with_inner_size(size_of(el, r.w as u32, r.h as u32));
            // A second window is left for the desktop to place, so it does not hide the first.
            if self.places.first() {
                attrs = attrs.with_position(PhysicalPosition::new(r.x, r.y)).with_maximized(p.maximized);
            }
        }
        if let Some(token) = self.token.take() {
            attrs = attrs.with_activation_token(ActivationToken::from_raw(token));
        }
        let window = match el.create_window(attrs) {
            Ok(window) => Rc::new(window),
            Err(e) => {
                eprintln!("quill: could not open a window: {e}");
                return el.exit();
            }
        };
        match Surface::new(&window) {
            Ok(surface) => self.surface = Some(surface),
            Err(e) => {
                eprintln!("quill: could not draw to the window: {e}");
                return el.exit();
            }
        }
        self.settings.scale = scale_of(&window);
        if self.settings.scale != 1.0 {
            self.fonts.update(&self.settings);
        }
        let wayland = on_wayland(&window);
        self.window = Some(window);
        if wayland {
            // Wayland only lets us copy with a key or click that the clipboard saw too.
            self.clipboard();
        }
        self.apply_backdrop();
        if self.settings.int(Id::Opacity) < 100 {
            self.apply_opacity();
        }
        self.resize();
        self.daily_check();
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: AppEvent) {
        let event = match event {
            AppEvent::Term(event) => event,
            AppEvent::Update(status) => {
                self.update = status;
                if let Some(m) = &mut self.menu {
                    m.dirty = true;
                }
                return;
            }
        };
        match event {
            TermEvent::Wakeup => self.terminal_changed(),
            TermEvent::PtyWrite(text) => self.write(text),
            TermEvent::Title(title) => {
                if let Some(w) = &self.window {
                    w.set_title(&title)
                }
            }
            TermEvent::ResetTitle => {
                if let Some(w) = &self.window {
                    w.set_title(TITLE)
                }
            }
            TermEvent::ClipboardStore(ClipboardType::Clipboard, text) => self.store(LinuxClipboardKind::Clipboard, text),
            TermEvent::ClipboardStore(ClipboardType::Selection, text) => self.store(LinuxClipboardKind::Primary, text),
            TermEvent::ColorRequest(i, format) => {
                let set = self.term.lock().colors()[i];
                let color = set.unwrap_or_else(|| {
                    let c = self.palette.get(i);
                    Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }
                });
                self.write(format(color));
            }
            TermEvent::TextAreaSizeRequest(format) => self.write(format(window_size(self.size, &self.fonts))),
            TermEvent::Bell if self.settings.int(Id::Bell) == 1 => {
                self.bell = Some(Instant::now());
                self.dirty = true;
            }
            TermEvent::Exit | TermEvent::ChildExit(_) => el.exit(),
            _ => {}
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.window.as_ref().is_none_or(|w| w.id() != id) {
            if self.menu.as_ref().is_some_and(|m| m.window.id() == id) {
                self.menu_event(event);
            }
            return;
        }
        match event {
            WindowEvent::CloseRequested => el.exit(),
            // A resize always follows, which draws everything again.
            WindowEvent::ScaleFactorChanged { .. } => {
                let scale = self.window.as_ref().map_or(1.0, |w| scale_of(w));
                if self.settings.scale != scale {
                    self.settings.scale = scale;
                    self.fonts.update(&self.settings);
                }
            }
            WindowEvent::Moved(_) => self.places_at = Some(Instant::now() + SETTLED),
            WindowEvent::Resized(_) => {
                self.places_at = Some(Instant::now() + SETTLED);
                if self.opened.elapsed() > SETTLED && matches!(self.surface, Some(Surface::X11(_))) {
                    self.stretch.resized(Instant::now());
                }
                self.resize()
            }
            // Quill draws from its own loop, so this is always the server asking for a repaint.
            WindowEvent::RedrawRequested => self.redraw_all(),
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                self.blink_from = Instant::now();
                if self.mode().contains(TermMode::FOCUS_IN_OUT) {
                    self.write(if focused { "\x1b[I" } else { "\x1b[O" });
                }
                self.dirty = true;
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.mods = mods.state();
                self.point();
            }
            WindowEvent::CursorLeft { .. } => {
                self.hovering = false;
                self.point();
            }
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => self.on_key(event),
            WindowEvent::MouseInput { state, button, .. } => self.on_button(state, button),
            WindowEvent::CursorMoved { position, .. } => self.on_move(position),
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(delta),
            _ => {}
        }
    }

    /// Everything queued has been handled: draw now, or wait until there is a reason to.
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if std::mem::take(&mut self.want_menu) {
            self.open_menu(el);
        }
        let now = Instant::now();
        if self.places_at.is_some_and(|t| t <= now) {
            self.remember_main();
            self.remember_menu();
            self.save_places();
        }
        if self.save_at.is_some_and(|t| t <= now) {
            self.save();
        }
        if self.drag_at.is_some_and(|t| t <= now) {
            self.scroll_selection(now);
        }
        if self.stretch.tick(now) {
            self.dirty = true;
        }
        if self.wake.is_some_and(|t| t <= now) {
            self.dirty = true;
        }
        let next = self.last_frame + Duration::from_micros(1_000_000 / self.settings.fps() as u64);
        if self.dirty && now >= next {
            self.draw();
        }
        let wake = if self.dirty { Some(next) } else { self.wake };
        let menu = self.draw_menu(now);
        match [wake, menu, self.save_at, self.places_at, self.drag_at, self.stretch.wake()].into_iter().flatten().min() {
            Some(at) => el.set_control_flow(ControlFlow::WaitUntil(at)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }

    fn exiting(&mut self, el: &ActiveEventLoop) {
        self.shut_down();
        // On Wayland these must not outlive the connection, which closes next.
        if el.is_wayland() {
            (self.menu, self.surface, self.clipboard, self.window) = (None, None, None, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    #[test]
    fn double_clicking_takes_whole_addresses() {
        for (text, col, wanted) in [
            ("see https://a.b/c?d=e x", 12, "https://a.b/c?d=e"),
            ("a.c:12:3: error: bad", 1, "a.c:12:3"),
            ("a.c:12:3: error: bad", 12, "error"),
            ("a : b", 2, ":"),
            (": b", 0, ":"),
            ("say \"hello\" (there)", 6, "hello"),
        ] {
            let mut term = Term::new(term_config(&Settings::default()), &TermSize::new(40, 3), VoidListener);
            let mut parser: Processor = Processor::new();
            parser.advance(&mut term, text.as_bytes());
            term.selection = Some(Selection::new(SelectionType::Semantic, Point::new(Line(0), Column(col)), Side::Left));
            drop_last_colon(&mut term);
            assert_eq!(term.selection_to_string().as_deref(), Some(wanted), "{text}");
        }
    }

    #[test]
    fn selecting_past_the_edge_scrolls() {
        let way = |y| drag_scroll(y, 600.0, 29.0);
        assert_eq!([way(-50.0), way(5.0), way(20.0), way(300.0), way(580.0), way(590.0), way(900.0)], [1, 1, 0, 0, 0, -1, -1]);
        assert_eq!([drag_scroll(0.0, 600.0, 0.0), drag_scroll(599.0, 600.0, 0.0), drag_scroll(5.0, 600.0, 0.0)], [1, -1, 0]);
    }

    #[test]
    fn a_wayland_size_does_not_lose_where_x11_was() {
        let old = Place { rect: Rect::new(40, 50, 800, 600), maximized: false };
        assert_eq!(keep_place(Some(old), 900, 500), Rect::new(40, 50, 900, 500));
        assert_eq!(keep_place(None, 900, 500), Rect::new(0, 0, 900, 500));
    }

    #[test]
    fn everything_grows_with_the_screen() {
        let mut s = Settings::default();
        assert_eq!((frame(800, 600, &s).border, frame(800, 600, &s).padding), (1, 28));
        s.scale = 1.5;
        assert_eq!((frame(800, 600, &s).border, frame(800, 600, &s).padding), (2, 42));
        s.scale = 0.5;
        assert_eq!(s.px(Id::BorderWidth), 1, "a thin border does not vanish");
        s.set(Id::BorderWidth, Value::Int(0));
        assert_eq!(s.px(Id::BorderWidth), 0, "and none stays none");
        let grip = |scale| edge_at(PhysicalPosition::new(8.0, 300.0), PhysicalSize::new(800, 600), scale);
        assert_eq!((grip(1.0), grip(2.0)), (None, Some(ResizeDirection::West)));
    }

    #[test]
    fn nothing_drawn_before_a_resize_can_reach_outside_after_it() {
        let sizes = [(1, 1), (2, 3), (3, 2), (40, 30), (30, 40), (41, 30), (40, 31), (39, 29), (1, 60), (60, 1)];
        for (w, h) in sizes {
            let mut drawn = vec![Rect::new(0, 0, w, h), Rect::new(w - 1, h - 1, 1, 1), Rect::new(w, 0, 5, h), Rect::new(0, h, w, 5)];
            for border in [1, 3, 12] {
                let mut buf = vec![0; (w * h) as usize];
                drawn.extend(stretch::inset(&mut Canvas::new(&mut buf, w as usize, h as usize), w, h, border, 1, 2));
            }
            for (nw, nh) in sizes {
                let from = vec![7; (nw * nh) as usize];
                let mut to = vec![0; from.len()];
                let whole = Rect::new(0, 0, nw, nh);
                for r in &drawn {
                    put_back(&mut to, &from, nw as usize, r.intersect(whole));
                }
                for (i, p) in to.iter().enumerate() {
                    let (x, y) = (i as i32 % nw, i as i32 / nw);
                    assert_eq!(*p == 7, drawn.iter().any(|r| r.contains(x, y)), "{w}x{h} to {nw}x{nh} at {x},{y}");
                }
            }
        }
    }

    /// What each line of the screen says, without the spaces at the end.
    fn screen(term: &Term<VoidListener>) -> Vec<String> {
        let g = term.grid();
        (0..g.screen_lines() as i32).map(|l| (0..g.columns()).map(|c| g[Line(l)][Column(c)].c).collect::<String>().trim_end().to_string()).collect()
    }

    /// A prompt like fish's: an arrow, and the time at the right edge.
    fn prompted(lines: &[&str], cols: usize, rows: usize) -> Term<VoidListener> {
        let mut term = Term::new(term_config(&Settings::default()), &TermSize::new(cols, rows), VoidListener);
        let mut parser: Processor = Processor::new();
        for l in lines {
            parser.advance(&mut term, format!("{l}\r\n").as_bytes());
        }
        parser.advance(&mut term, format!("» \x1b[{}G18:39\r\x1b[2C", cols - 5).as_bytes());
        term
    }

    #[test]
    fn narrowing_keeps_a_prompt_and_what_is_above_it_on_the_screen() {
        for lines in [vec![], vec!["neofetch", "OS: Linux", "Shell: fish"]] {
            let mut term = prompted(&lines.iter().map(|s| &**s).collect::<Vec<_>>(), 80, 24);
            let start = screen(&term);
            for cols in [40, 70, 25, 60, 33, 80] {
                fit(&mut term, Size { cols, rows: 24 });
                let now = screen(&term);
                assert_eq!(&now[..lines.len()], &start[..lines.len()], "{cols} columns: what was above moved");
                assert!(now[lines.len()].starts_with("»"), "{cols} columns: the prompt is gone: {now:?}");
                assert_eq!(term.grid().cursor.point, Point::new(Line(lines.len() as i32), Column(2)), "{cols} columns");
                assert_eq!(term.grid().history_size(), 0);
            }
            assert_eq!(screen(&term), start, "back where it began");
            assert!(!screen(&term).concat().contains(MARK));
        }
    }

    #[test]
    fn the_cursor_stays_put_in_odd_places_and_the_mark_never_shows() {
        // At the very end of a full line, typing in the middle of a wrapped command, and on the bottom line.
        let long = "y".repeat(79);
        for (text, cols) in [(format!("{long}z"), 80), ("» echo a very long command here".to_string(), 20), ("ab".to_string(), 3)] {
            let mut term = Term::new(term_config(&Settings::default()), &TermSize::new(cols, 5), VoidListener);
            let mut parser: Processor = Processor::new();
            parser.advance(&mut term, format!("1\r\n2\r\n3\r\n4\r\n{text}\x1b[D\x1b[D").as_bytes());
            for c in [cols / 2 + 1, cols + 7, cols.saturating_sub(1).max(2), cols] {
                fit(&mut term, Size { cols: c, rows: 5 });
                let p = term.grid().cursor.point;
                assert!(p.line.0 >= 0 && (p.line.0 as usize) < 5 && p.column.0 < c, "{text}: {p:?}");
                let all: String = (-(term.grid().history_size() as i32)..5).flat_map(|l| (0..c).map(move |x| (l, x))).map(|(l, x)| term.grid()[Line(l)][Column(x)].c).collect();
                assert!(!all.contains(MARK), "{text}");
            }
        }
    }

    #[test]
    fn a_full_screen_resizes_as_it_always_did() {
        let lines: Vec<String> = (0..30).map(|i| format!("line {i} {}", "x".repeat(i))).collect();
        let lines: Vec<&str> = lines.iter().map(|s| &**s).collect();
        let (mut ours, mut plain) = (prompted(&lines, 80, 24), prompted(&lines, 80, 24));
        for cols in [40, 70, 25, 80] {
            fit(&mut ours, Size { cols, rows: 24 });
            plain.resize(Size { cols, rows: 24 });
            assert_eq!(screen(&ours), screen(&plain));
            assert_eq!(ours.grid().cursor.point, plain.grid().cursor.point);
        }
    }

    #[test]
    fn merging_covers_everything_once() {
        let r = Rect::new;
        let merged = merge([r(0, 0, 10, 10), r(50, 0, 5, 5), r(5, 5, 10, 10), r(0, 0, 0, 9), r(14, 14, 40, 2)].into_iter());
        for (i, a) in merged.iter().enumerate() {
            for b in &merged[i + 1..] {
                assert!(a.intersect(*b).empty());
            }
        }
        for (x, y) in [(0, 0), (14, 14), (52, 2), (53, 15)] {
            assert!(merged.iter().any(|r| r.contains(x, y)));
        }
    }
}
