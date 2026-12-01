//! The settings window.

use super::*;

pub const TITLE: &str = "Quill Settings";

pub struct Menu {
    pub window: Rc<Window>,
    surface: Surface,
    mouse: PhysicalPosition<f64>,
    icon: Option<CursorIcon>,
    pub focused: bool,
    pub dirty: bool,
    pub wake: Option<Instant>,
    last_frame: Instant,
    opened: Instant,
    stretch: Stretch,
}

impl Menu {
    fn frame(&self) -> Frame {
        let size = self.window.inner_size();
        Frame { w: size.width as usize, h: size.height as usize, border: (scale_of(&self.window).round() as usize).max(1), padding: 0 }
    }
}

impl Quill {
    pub(super) fn open_menu(&mut self, el: &ActiveEventLoop) {
        let mut again = false;
        if let Some(menu) = &self.menu {
            if !el.is_wayland() {
                menu.window.set_minimized(false);
                menu.window.focus_window();
                return;
            }
            // Wayland windows cannot raise themselves, but new ones open in front.
            self.remember_menu();
            again = true;
            self.panel.release();
            self.menu = None;
        }
        let name = self.settings.text(Id::Font);
        self.panel.set_missing_font((!font::installed(name)).then(|| name.to_string()));
        if self.panel.needs_fonts() {
            self.panel.set_fonts(font::families());
        }
        let scale = self.settings.frac(Id::MenuScale);
        let size = ((600.0 * scale) as i32, (680.0 * scale) as i32);
        let screens = screens(el);
        let remembered = self.places.settings.filter(|_| self.settings.on(Id::Remember));
        let rect = match (remembered, self.window.as_ref().and_then(|w| rect_of(w))) {
            (Some(p), _) if el.is_wayland() => Some(p.rect),
            (Some(p), _) => Some(place::fit(p.rect, &screens)),
            (None, Some(main)) => Some(place::beside(main, size, &screens)),
            (None, None) => None,
        };
        let mut attrs = themed(el, Window::default_attributes())
            .with_title(TITLE)
            .with_name("quill", "quill-settings")
            .with_window_icon(Icon::from_rgba(logo::icon(64), 64, 64).ok())
            .with_decorations(false)
            .with_min_inner_size(size_of(el, 340, 280))
            .with_inner_size(size_of(el, size.0 as u32, size.1 as u32));
        if let Some(r) = rect {
            attrs = attrs.with_position(PhysicalPosition::new(r.x, r.y)).with_inner_size(size_of(el, r.w as u32, r.h as u32));
        }
        let made = el.create_window(attrs).map_err(|e| e.to_string()).and_then(|window| {
            let window = Rc::new(window);
            let surface = Surface::new(&window)?;
            Ok((window, surface))
        });
        let (window, surface) = match made {
            Ok(made) => made,
            Err(e) => return eprintln!("quill: could not open the settings: {e}"),
        };
        backdrop(&window, panel::PAPER);
        let now = Instant::now();
        self.selecting = false;
        if !again {
            self.panel.open();
        }
        self.menu = Some(Menu {
            window,
            surface,
            mouse: PhysicalPosition::new(-1.0, -1.0),
            icon: None,
            focused: false,
            dirty: true,
            wake: None,
            last_frame: now - Duration::from_millis(100),
            opened: now,
            stretch: Stretch::default(),
        });
    }

    pub(super) fn close_menu(&mut self) {
        let actions = self.panel.close(&mut self.settings);
        self.act(actions);
        self.remember_menu();
        self.menu = None;
        self.save_places();
        self.dirty = true;
    }

    pub(super) fn remember_menu(&mut self) {
        if let Some(menu) = self.menu.as_ref().filter(|m| m.opened.elapsed() > SETTLED) {
            remember(&menu.window, &mut self.places.settings);
        }
    }

    /// Calls into the menu with everything it needs.
    pub(super) fn menu<T>(&mut self, f: impl FnOnce(&mut Panel, &mut panel::Ctx, &mut Settings) -> T) -> Option<T> {
        let frame = self.menu.as_ref()?.frame();
        let mut shown = self.settings.clone();
        shown.scale = self.menu.as_ref().map_or(1.0, |m| scale_of(&m.window));
        let cell = self.cell_size();
        let ui = self.ui.get_or_insert_with(UiFont::new);
        let repo = update::repository();
        let mut ctx = panel::Ctx { s: &shown, ui, frame, cell, update: &self.update, repo: repo.as_deref(), now: Instant::now() };
        Some(f(&mut self.panel, &mut ctx, &mut self.settings))
    }

    fn menu_input(&mut self, f: impl FnOnce(&mut Panel, &mut panel::Ctx, &mut Settings) -> Vec<Action>) {
        let actions = self.menu(f).unwrap_or_default();
        self.act(actions);
    }

    fn hover_menu(&mut self) {
        let Some(m) = &mut self.menu else { return };
        m.dirty = true;
        let (x, y) = (m.mouse.x as i32, m.mouse.y as i32);
        self.menu(|p, c, _| p.hover(c, x, y));
    }

    fn menu_edge(&self) -> Option<ResizeDirection> {
        let m = self.menu.as_ref()?;
        if m.window.is_maximized() {
            return None;
        }
        let size = m.window.inner_size();
        edge_at(m.mouse, size, scale_of(&m.window))
    }

    pub(super) fn menu_event(&mut self, event: WindowEvent) {
        let Some(m) = &mut self.menu else { return };
        match event {
            WindowEvent::CloseRequested => self.close_menu(),
            WindowEvent::Resized(_) | WindowEvent::Moved(_) => {
                if matches!(event, WindowEvent::Resized(_)) && matches!(m.surface, Surface::X11(_)) {
                    m.stretch.resized(Instant::now());
                }
                m.dirty = true;
                self.places_at = Some(Instant::now() + SETTLED);
            }
            WindowEvent::RedrawRequested => m.dirty = true,
            WindowEvent::Focused(focused) => {
                m.focused = focused;
                m.dirty = true;
                self.blink_from = Instant::now();
                self.dirty = true;
            }
            WindowEvent::ModifiersChanged(mods) => self.mods = mods.state(),
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } if event.state == ElementState::Pressed => self.menu_key(&event),
            WindowEvent::CursorMoved { position, .. } => {
                m.mouse = position;
                m.dirty |= m.stretch.pointer(Instant::now());
                if self.panel.dragging() {
                    let actions = self.panel.drag(&mut self.settings, position.x as i32, position.y as i32);
                    return self.act(actions);
                }
                self.hover_menu();
                let icon = match self.menu_edge() {
                    Some(edge) => edge.into(),
                    None if self.panel.over_text() => CursorIcon::Text,
                    None if self.panel.over_button() => CursorIcon::Pointer,
                    None => CursorIcon::Default,
                };
                if let Some(m) = self.menu.as_mut().filter(|m| m.icon != Some(icon)) {
                    m.icon = Some(icon);
                    m.window.set_cursor(icon);
                }
            }
            WindowEvent::CursorLeft { .. } if !self.panel.dragging() => {
                m.mouse = PhysicalPosition::new(-1.0, -1.0);
                self.hover_menu();
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                let (x, y) = (m.mouse.x as i32, m.mouse.y as i32);
                let window = m.window.clone();
                m.dirty = true;
                if state == ElementState::Released {
                    self.panel.release();
                } else if let Some(edge) = self.menu_edge() {
                    if let Some(m) = self.menu.as_mut().filter(|m| matches!(m.surface, Surface::X11(_))) {
                        m.stretch.start(Instant::now());
                        // Drawn now, whatever the frame rate.
                        (m.dirty, m.last_frame) = (true, Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or(m.opened));
                        self.draw_menu(Instant::now());
                    }
                    let _ = window.drag_resize_window(edge);
                } else {
                    self.menu_input(|p, c, s| p.press(c, s, x, y));
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let notches = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(p) => p.y / 48.0,
                };
                self.panel.wheel(notches * 3.0);
                self.hover_menu();
            }
            _ => {}
        }
    }

    fn menu_key(&mut self, event: &KeyEvent) {
        use panel::Key as K;
        let (ctrl, shift) = (self.mods.control_key(), self.mods.shift_key());
        let key = match &event.logical_key {
            Key::Named(n) => match n {
                NamedKey::Enter => K::Enter,
                NamedKey::Escape => K::Escape,
                NamedKey::Tab if shift => K::BackTab,
                NamedKey::Tab => K::Tab,
                NamedKey::ArrowLeft => K::Left,
                NamedKey::ArrowRight => K::Right,
                NamedKey::ArrowUp => K::Up,
                NamedKey::ArrowDown => K::Down,
                NamedKey::Home => K::Home,
                NamedKey::End => K::End,
                NamedKey::PageUp => K::PageUp,
                NamedKey::PageDown => K::PageDown,
                NamedKey::Backspace => K::Backspace,
                NamedKey::Delete => K::Delete,
                NamedKey::Space => K::Char(' '),
                _ => return,
            },
            Key::Character(c) if ctrl => match c.to_lowercase().as_str() {
                "a" => K::SelectAll,
                "c" => K::Copy,
                "v" => K::Paste,
                "," | "<" | "w" => return self.close_menu(),
                "+" | "=" => return self.zoom(1),
                "-" => return self.zoom(-1),
                "0" => return self.zoom(0),
                _ => return,
            },
            Key::Character(c) if !self.mods.alt_key() && !self.mods.super_key() => {
                for c in c.chars() {
                    self.menu_input(|p, x, s| p.key(x, s, K::Char(c)));
                }
                return;
            }
            _ => return,
        };
        self.menu_input(|p, c, s| p.key(c, s, key));
    }

    /// Draws the settings window if it needs it. Returns when it next will.
    pub(super) fn draw_menu(&mut self, now: Instant) -> Option<Instant> {
        let tick = Duration::from_micros(1_000_000 / self.settings.fps() as u64);
        let m = self.menu.as_mut()?;
        if m.stretch.tick(now) {
            m.dirty = true;
        }
        if m.wake.is_some_and(|t| t <= now) {
            m.dirty = true;
        }
        if !m.dirty {
            return m.wake.into_iter().chain(m.stretch.wake()).min();
        }
        if now < m.last_frame + tick {
            return Some(m.last_frame + tick);
        }
        m.dirty = false;
        m.last_frame = now;
        m.wake = None;
        let frame = m.frame();
        let mut pixels = vec![0x4a4a4a; frame.w * frame.h];
        self.menu(|p, ctx, _| p.draw(ctx, &mut Canvas::new(&mut pixels, frame.w, frame.h)));
        let again = self.panel.animating();
        let m = self.menu.as_mut()?;
        let (w, h) = (NonZeroU32::new(frame.w as u32)?, NonZeroU32::new(frame.h as u32)?);
        if m.stretch.active() {
            let (w, h) = (frame.w as i32, frame.h as i32);
            stretch::inset(&mut Canvas::new(&mut pixels, frame.w, frame.h), w, h, frame.border as i32, 0x4a4a4a, panel::PAPER);
        }
        let mut retry = false;
        if let Some(mut buf) = m.surface.buffer(w, h) {
            buf.copy_from_slice(&pixels);
            let wayland = matches!(buf, Buffer::Wayland(_));
            let whole = Rect::new(0, 0, frame.w as i32, frame.h as i32);
            retry = buf.present(&[whole]).is_err() && wayland;
        }
        m.wake = (again || retry).then(|| now + tick);
        m.wake.into_iter().chain(m.stretch.wake()).min()
    }

    /// Looks for an update in the background. `quiet` keeps failures to itself.
    pub(super) fn check_updates(&mut self, quiet: bool) {
        if self.update.busy() || matches!(self.update, Status::Installed(_)) {
            return;
        }
        let Some(repo) = update::repository() else { return };
        self.update = Status::Checking;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let status = match update::check(&repo) {
                Status::Failed(_) if quiet => Status::Idle,
                status => status,
            };
            let _ = proxy.send_event(AppEvent::Update(status));
        });
    }

    pub(super) fn install_update(&mut self) {
        let (Status::Available(new), Some(repo)) = (self.update.clone(), update::repository()) else { return };
        self.update = Status::Installing(new.clone());
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let status = update::install(&repo, &new);
            let _ = proxy.send_event(AppEvent::Update(status));
        });
    }

    /// At most once a day, however often Quill is opened.
    pub(super) fn daily_check(&mut self) {
        if !self.settings.on(Id::AutoCheck) || update::repository().is_none() {
            return;
        }
        let stamp = settings::state_dir().join("checked");
        let recent = std::fs::metadata(&stamp).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if recent.is_some_and(|age| age < Duration::from_secs(24 * 60 * 60)) {
            return;
        }
        let _ = place::write(&stamp, "");
        self.check_updates(true);
    }
}
