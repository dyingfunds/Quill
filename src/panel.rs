//! What is inside the settings window. One function lays out and draws it, so clicks always match what is shown.

use crate::canvas::{Canvas, Mix, Rect};
use crate::cursor::{self, Look, Motion, Shape};
use crate::font::UiFont;
use crate::logo;
use crate::render::Frame;
use crate::settings::*;
use crate::update::Status;
use std::time::{Duration, Instant};
use swash::zeno::{Cap, Command, PathBuilder, Stroke, Transform};

const INK: u32 = 0xf5f5f5;
pub const PAPER: u32 = 0x0e0e0e;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Button {
    PlayOpening,
    CheckUpdates,
    InstallUpdate,
    OpenConfig,
    ResetAll,
}

/// Something the app has to do.
#[derive(Clone, PartialEq, Debug)]
pub enum Action {
    Changed(Vec<Id>),
    Press(Button),
    PasteText,
    CopyText(String),
    Close,
    /// Nothing in particular was pressed, so the window can be dragged by it.
    Move,
}

/// The About page. A constant, so that searching can look through it too.
const ABOUT: [Row; 16] = [
    Row::About,
    Row::Update,
    Row::Set(Id::AutoCheck),
    Row::Heading("Shortcuts"),
    Row::Info("Right-click, Ctrl+comma", "These settings"),
    Row::Info("Ctrl+Shift+C", "Copy"),
    Row::Info("Ctrl+Shift+V", "Paste"),
    Row::Info("Ctrl+click", "Open a link"),
    Row::Info("Ctrl+Plus, Ctrl+Minus", "Text size"),
    Row::Info("Ctrl+0", "Normal text size"),
    Row::Info("Shift+PageUp, PageDown", "Scroll back"),
    Row::Info("F11", "Full screen"),
    Row::Info("Drag the top edge", "Move the window"),
    Row::Heading("Settings"),
    Row::Press(Button::OpenConfig, "Config file", "Open"),
    Row::Press(Button::ResetAll, "Reset every setting", "Reset"),
];

/// Something that can be pointed at.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hot {
    Panel,
    Close,
    Search,
    ClearSearch,
    Tab(Section),
    Press(Button),
    Toggle(Id),
    Slider(Id),
    Number(Id),
    Option(Id, usize),
    Drop(Id),
    DropItem(usize),
    DropList,
    Swatch(Id),
    Square(Id),
    Hue(Id),
    Shade(Id, u32),
    Hex(Id),
    Text(Id),
    Theme(usize),
    Reset(Id),
    Scrollbar,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Heading(&'static str),
    Info(&'static str, &'static str),
    Set(Id),
    Themes,
    Palette,
    Preview,
    Press(Button, &'static str, &'static str),
    About,
    Update,
    Nothing,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum FieldFor {
    Search,
    Number(Id),
    Hex(Id),
    Text(Id),
}

struct Field {
    what: FieldFor,
    text: Vec<char>,
    caret: usize,
    all: bool,
}

struct Drop {
    id: Id,
    options: Vec<String>,
    scroll: i32,
    /// Highlighted by the arrow keys.
    at: usize,
}

struct Item {
    /// The part that can be clicked.
    rect: Rect,
    /// All of it, including what is scrolled out of view.
    whole: Rect,
    hot: Hot,
}

/// What the menu needs to know to draw itself.
pub struct Ctx<'a> {
    pub s: &'a Settings,
    pub ui: &'a mut UiFont,
    pub frame: Frame,
    pub cell: (usize, usize),
    pub update: &'a Status,
    pub repo: Option<&'a str>,
    pub now: Instant,
}

pub struct Panel {
    open: bool,
    section: Section,
    query: String,
    scroll: i32,
    content: i32,
    view: i32,
    hover: Option<Hot>,
    focus: Option<Hot>,
    /// What is held, where it was when it was grabbed, and the menu's scale then.
    drag: Option<(Hot, Rect, f32)>,
    picker: Option<Id>,
    hsv: (f32, f32, f32),
    drop: Option<Drop>,
    field: Option<Field>,
    sure: bool,
    note: Option<(String, Instant)>,
    families: Vec<String>,
    /// The chosen font, when it is not installed.
    missing: Option<String>,
    scale: f32,
    demo: Motion,
    demo_start: Option<Instant>,
    reveal: bool,
}

pub enum Key {
    Char(char),
    Enter,
    Escape,
    Tab,
    BackTab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Backspace,
    Delete,
    SelectAll,
    Copy,
    Paste,
}

impl Panel {
    pub fn new() -> Panel {
        Panel {
            open: false,
            section: Section::Look,
            query: String::new(),
            scroll: 0,
            content: 0,
            view: 0,
            hover: None,
            focus: None,
            drag: None,
            picker: None,
            hsv: (0.0, 0.0, 0.0),
            drop: None,
            field: None,
            sure: false,
            note: None,
            families: vec![],
            missing: None,
            scale: 1.0,
            demo: Motion::default(),
            demo_start: None,
            reveal: false,
        }
    }

    pub fn open(&mut self) {
        self.open = true;
        self.sure = false;
        self.focus = None;
        self.hover = None;
    }

    /// Finishes whatever is being typed, then closes.
    pub fn close(&mut self, s: &mut Settings) -> Vec<Action> {
        let actions = self.commit(s);
        self.open = false;
        (self.drop, self.picker, self.drag, self.hover, self.focus) = (None, None, None, None, None);
        self.query.clear();
        self.scroll = 0;
        self.demo = Motion::default();
        self.demo_start = None;
        actions
    }

    pub fn say(&mut self, text: String, now: Instant) {
        self.note = Some((text, now));
    }

    pub fn needs_fonts(&self) -> bool {
        self.families.is_empty()
    }

    pub fn set_missing_font(&mut self, name: Option<String>) {
        self.missing = name;
    }

    pub fn set_fonts(&mut self, families: Vec<String>) {
        self.families = families;
    }

    /// Something in the menu is moving by itself.
    pub fn animating(&self) -> bool {
        self.open && (self.demo_start.is_some() || self.note.is_some())
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    // ---- geometry ----

    fn area(&self, frame: &Frame) -> Rect {
        frame.inside()
    }

    fn rows(&self) -> Vec<Row> {
        let query = self.query.trim().to_lowercase();
        let mut rows = vec![];
        let found = |texts: &[&str]| {
            query.split_whitespace().all(|w| texts.iter().any(|t| t.to_lowercase().contains(w)))
        };
        let choices = |d: &Def| match d.kind {
            Kind::Choice(_, options) => options.join(" "),
            _ => String::new(),
        };
        if !query.is_empty() {
            for section in Section::ALL {
                let hit = |d: &&Def| {
                    d.section == section
                        && found(&[d.label, d.help, section.name(), d.key, keywords(d.id), &choices(d)])
                };
                let mut hits: Vec<Row> =
                    DEFS.iter().filter(hit).map(|d| if d.id == Id::Theme { Row::Themes } else { Row::Set(d.id) }).collect();
                // Shortcuts and buttons can be looked for too.
                if section == Section::About {
                    hits.extend(ABOUT.iter().filter(|row| match row {
                        Row::Info(keys, what) => found(&[keys, what, "shortcuts keys"]),
                        Row::Press(Button::ResetAll, label, _) => found(&[label, "default undo restore"]),
                        Row::Press(_, label, _) => found(&[label]),
                        Row::Update => found(&["update upgrade version install"]),
                        _ => false,
                    }));
                }
                if !hits.is_empty() {
                    rows.push(Row::Heading(section.name()));
                    rows.extend(hits);
                }
            }
            if rows.is_empty() {
                rows.push(Row::Nothing);
            }
            return rows;
        }
        if matches!(self.section, Section::Cursor | Section::Trail) {
            rows.push(Row::Preview);
        }
        if self.section == Section::About {
            return ABOUT.to_vec();
        }
        for d in DEFS.iter().filter(|d| d.section == self.section) {
            match d.id {
                Id::Theme => rows.push(Row::Themes),
                Id::Ansi0 => rows.push(Row::Palette),
                id if THEME_IDS[6..].contains(&id) => {}
                id => rows.push(Row::Set(id)),
            }
        }
        if self.section == Section::Opening {
            rows.push(Row::Press(Button::PlayOpening, "Try it", "Play"));
        }
        rows
    }

    /// Lays everything out, drawing it when there is a canvas.
    fn run(&mut self, ctx: &mut Ctx, canvas: Option<&mut Canvas>) -> Vec<Item> {
        match canvas {
            Some(canvas) => self.run_on(ctx, canvas, true),
            None => self.run_on(ctx, &mut Canvas::new(&mut [], 0, 0), false),
        }
    }

    fn run_on(&mut self, ctx: &mut Ctx, canvas: &mut Canvas, drawing: bool) -> Vec<Item> {
        let area = self.area(&ctx.frame);
        self.scale = scale_for(ctx.s, &ctx.frame);
        let clip = canvas.clip;
        canvas.clip = clip.intersect(area).intersect(ctx.frame.inside());
        let scale = scale_for(ctx.s, &ctx.frame);
        let mut p = Painter {
            c: canvas,
            items: vec![],
            hover: if self.drag.is_some() { self.drag.map(|d| d.0) } else { self.hover },
            focus: self.focus,
            scale,
            drawing,
            clip: area,
            dim: false,
        };
        self.layout(ctx, &mut p, area);
        let items = p.items;
        canvas.clip = clip;
        items
    }

    fn layout(&mut self, ctx: &mut Ctx, p: &mut Painter, area: Rect) {
        let scale = scale_for(ctx.s, &ctx.frame);
        let u = |n: i32| (n as f32 * scale) as i32;
        p.item(area, Hot::Panel);
        p.c.fill(area, PAPER);
        p.c.fill(Rect::new(area.x, area.y, 1, area.h), 0x3a3a3a);

        // Header: feather, search, close.
        let pad = u(14);
        let head = u(52);
        let mark = u(22);
        if p.drawing {
            let at = logo::centered((area.x + pad + mark / 2) as f32, (area.y + head / 2) as f32, mark as f32 * 1.15);
            logo::draw(p.c, at, INK, 1.0);
        }
        let x = Rect::new(area.right() - pad - u(28), area.y + (head - u(28)) / 2, u(28), u(28));
        p.item(x, Hot::Close);
        p.hover_box(x, Hot::Close, u(6));
        p.cross(x, u(5) as f32, INK, p.bright(Hot::Close));
        let search = Rect::new(area.x + pad + mark + u(12), area.y + (head - u(32)) / 2, x.x - u(10) - (area.x + pad + mark + u(12)), u(32));
        self.search_box(ctx, p, search);

        let top = area.y + head;
        p.c.fill(Rect::new(area.x, top - 1, area.w, 1), 0x2a2a2a);

        // Section list, or nothing when there is no room for one.
        let wide = area.w >= u(420) && top + u(8) + u(34) * Section::ALL.len() as i32 <= area.bottom();
        let rail = if wide { u(112) } else { 0 };
        if wide {
            let mut y = top + u(8);
            for section in Section::ALL {
                let r = Rect::new(area.x + u(8), y, rail - u(12), u(32));
                let on = section == self.section && self.query.is_empty();
                p.item(r, Hot::Tab(section));
                if on {
                    p.c.round(r, u(6), INK, 255);
                } else {
                    p.hover_box(r, Hot::Tab(section), u(6));
                }
                p.ring(r, Hot::Tab(section), u(6));
                let color = if on { PAPER } else { INK };
                let a = if on { 255 } else { p.bright(Hot::Tab(section)) };
                p.text(ctx.ui, section.name(), r.x + u(10), p.middle(r, u(13)), u(13), on, color, a);
                if section == Section::About && matches!(ctx.update, Status::Available(_)) {
                    let c = if on { PAPER } else { INK };
                    p.c.dot((r.right() - u(12)) as f32, (r.y + r.h / 2) as f32, u(4) as f32, c, 1.0, Mix::Over);
                }
                y += u(34);
            }
        } else if self.query.is_empty() {
            // Narrow: sections become a strip of two rows.
            let cols = 5;
            let cw = (area.w - 2 * pad) / cols;
            for (i, section) in Section::ALL.into_iter().enumerate() {
                let r = Rect::new(area.x + pad + (i as i32 % cols) * cw, top + u(6) + (i as i32 / cols) * u(28), cw - u(4), u(26));
                let on = section == self.section;
                p.item(r, Hot::Tab(section));
                if on {
                    p.c.round(r, u(6), INK, 255);
                } else {
                    p.hover_box(r, Hot::Tab(section), u(6));
                }
                p.ring(r, Hot::Tab(section), u(6));
                let label = ctx.ui.fit(section.name(), u(10) as f32, on, r.w - u(2));
                p.text(ctx.ui, &label, r.x + u(4), p.middle(r, u(10)), u(10), on, if on { PAPER } else { INK }, 255);
            }
        }
        let top = if wide || !self.query.is_empty() { top } else { top + u(64) };

        // A message along the bottom.
        let mut bottom = area.bottom();
        if self.note.as_ref().is_some_and(|(_, at)| ctx.now.saturating_duration_since(*at) > Duration::from_secs(5)) {
            self.note = None;
        }
        if let Some((text, _)) = self.note.clone() {
            let lines = ctx.ui.wrap(&text, u(12) as f32, area.w - 2 * pad);
            let h = lines.len() as i32 * u(16) + u(14);
            bottom -= h;
            let bar = Rect::new(area.x, bottom, area.w, h);
            p.c.fill(bar, INK);
            for (i, line) in lines.iter().enumerate() {
                p.text(ctx.ui, line, bar.x + pad, bar.y + u(7) + u(12) + i as i32 * u(16), u(12), false, PAPER, 255);
            }
        }

        // The settings themselves.
        let view = Rect::new(area.x + rail, top, area.w - rail, (bottom - top).max(0));
        if wide {
            p.c.fill(Rect::new(view.x, view.y, 1, view.h), 0x2a2a2a);
        }
        self.view = view.h;
        let outer = (p.clip, p.c.clip);
        p.clip = view;
        p.c.clip = p.c.clip.intersect(view);
        let col = Rect::new(view.x + u(16), view.y, view.w - u(32), view.h);
        let mut y = view.y + u(14) - self.scroll;
        let start = y;
        let mut focused = None;
        let mut anchor = None;
        for row in self.rows() {
            let before = p.items.len();
            y = self.row(ctx, p, row, col, y, &mut anchor);
            if let Some(i) = p.items[before..].iter().find(|i| Some(i.hot) == self.focus) {
                focused = Some((i.whole.y - u(34), i.whole.bottom() + u(8)));
            }
        }
        y += u(16);
        self.content = y - start + u(14);
        let most = (self.content - view.h).max(0);
        // Keyboard focus scrolls itself into view.
        if std::mem::take(&mut self.reveal) {
            if let Some((a, b)) = focused {
                if a < view.y {
                    self.scroll -= view.y - a;
                } else if b > view.bottom() {
                    self.scroll += b - view.bottom();
                }
            }
        }
        self.scroll = self.scroll.clamp(0, most);
        (p.clip, p.c.clip) = outer;
        if most > 0 {
            let track = Rect::new(view.right() - u(8), view.y + 2, u(6), view.h - 4);
            let h = (track.h as i64 * view.h as i64 / self.content as i64).max(u(24) as i64).min(track.h as i64) as i32;
            let thumb = Rect::new(track.x, track.y + (track.h - h) * self.scroll / most, track.w, h);
            p.item(Rect::new(track.x - u(3), track.y, track.w + u(5), track.h), Hot::Scrollbar);
            p.c.round(thumb, u(3), INK, if p.lit(Hot::Scrollbar) { 150 } else { 60 });
        }
        self.dropdown(ctx, p, anchor, area);
    }

    fn search_box(&mut self, ctx: &mut Ctx, p: &mut Painter, r: Rect) {
        let scale = scale_for(ctx.s, &ctx.frame);
        let u = |n: i32| (n as f32 * scale) as i32;
        p.item(r, Hot::Search);
        let active = self.editing(FieldFor::Search).is_some();
        p.c.round(r, u(7), 0x1c1c1c, 255);
        p.c.outline(r, u(7), INK, if active { 220 } else { 50 });
        let (cx, cy) = ((r.x + u(15)) as f32, (r.y + r.h / 2 - u(1)) as f32);
        p.magnifier(cx, cy, u(4) as f32, if active { 255 } else { 130 });
        let mut text = Rect::new(r.x + u(28), r.y, r.w - u(34), r.h);
        if !self.query.is_empty() {
            let x = Rect::new(r.right() - u(28), r.y + u(4), u(24), r.h - u(8));
            text.w -= u(24);
            p.item(x, Hot::ClearSearch);
            p.cross(x, u(4) as f32, INK, p.bright(Hot::ClearSearch));
        }
        let shown = self.query.clone();
        self.field_text(ctx, p, text, FieldFor::Search, &shown, "Search settings", u(13));
    }

    fn editing(&self, what: FieldFor) -> Option<&Field> {
        self.field.as_ref().filter(|f| f.what == what)
    }

    /// Text in a box, with its caret while it is being edited.
    #[allow(clippy::too_many_arguments)]
    fn field_text(&self, ctx: &mut Ctx, p: &mut Painter, r: Rect, what: FieldFor, value: &str, hint: &str, size: i32) {
        let base = p.middle(r, size);
        let px = size as f32;
        match self.editing(what) {
            Some(f) => {
                let before: String = f.text[..f.caret].iter().collect();
                let all: String = f.text.iter().collect();
                let at = ctx.ui.width(&before, px, false);
                let shift = (at - r.w + 4).max(0);
                let old = p.c.clip;
                p.c.clip = old.intersect(r);
                if f.all && !all.is_empty() {
                    let w = ctx.ui.width(&all, px, false);
                    p.c.tint(Rect::new(r.x - shift - 1, base - size, w + 2, size * 5 / 4), INK, 60);
                }
                if all.is_empty() {
                    let hint = ctx.ui.fit(hint, px, false, r.w);
                    p.text(ctx.ui, &hint, r.x, base, size, false, INK, 90);
                }
                p.text(ctx.ui, &all, r.x - shift, base, size, false, INK, 255);
                p.c.fill(Rect::new(r.x - shift + at, base - size, 1.max(size / 10), size * 5 / 4), INK);
                p.c.clip = old;
            }
            None if value.is_empty() => {
                let hint = ctx.ui.fit(hint, px, false, r.w);
                p.text(ctx.ui, &hint, r.x, base, size, false, INK, 110);
            }
            None => {
                let value = ctx.ui.fit(value, px, false, r.w);
                p.text(ctx.ui, &value, r.x, base, size, false, INK, 255);
            }
        }
    }

    /// Draws one row from `y` and returns where the next one starts.
    fn row(&mut self, ctx: &mut Ctx, p: &mut Painter, row: Row, col: Rect, y: i32, anchor: &mut Option<Rect>) -> i32 {
        let scale = scale_for(ctx.s, &ctx.frame);
        let u = |n: i32| (n as f32 * scale) as i32;
        match row {
            Row::Heading(text) => {
                p.text(ctx.ui, text, col.x, y + u(20), u(15), true, INK, 255);
                y + u(34)
            }
            Row::Nothing => {
                p.text(ctx.ui, "Nothing matches that.", col.x, y + u(20), u(13), false, INK, 160);
                y + u(34)
            }
            Row::Info(keys, what) => {
                let w = ctx.ui.width(what, u(12) as f32, false);
                p.text(ctx.ui, what, col.right() - w, y + u(14), u(12), false, INK, 160);
                let keys = ctx.ui.fit(keys, u(12) as f32, false, col.w - w - u(8));
                p.text(ctx.ui, &keys, col.x, y + u(14), u(12), false, INK, 255);
                y + u(24)
            }
            Row::About => {
                let size = u(92);
                if p.drawing {
                    let at = logo::centered(col.x as f32 + col.w as f32 / 2.0, (y + size / 2 + u(6)) as f32, size as f32);
                    logo::draw(p.c, at, INK, 1.0);
                }
                let mut center = |text: &str, y: i32, size: i32, bold: bool, a: u32| {
                    let w = ctx.ui.width(text, size as f32, bold);
                    p.text(ctx.ui, text, col.x + (col.w - w) / 2, y, size, bold, INK, a);
                };
                center("Quill", y + size + u(34), u(20), true, 255);
                center(concat!("Version ", env!("CARGO_PKG_VERSION")), y + size + u(54), u(12), false, 150);
                y + size + u(80)
            }
            Row::Update => {
                let (text, button) = match (ctx.update, ctx.repo) {
                    (Status::Installed(v), _) => (format!("Version {v} is installed. Close Quill and open it again to use it."), None),
                    (Status::Installing(v), _) => (format!("Downloading version {v}..."), None),
                    (_, None) => ("This copy of Quill has nowhere to get updates from.".into(), None),
                    (Status::Checking, _) => ("Checking...".into(), None),
                    (Status::Available(v), _) => (format!("Version {v} is ready to install."), Some(("Update now", Button::InstallUpdate))),
                    (Status::UpToDate, _) => ("You have the newest version.".into(), Some(("Check again", Button::CheckUpdates))),
                    (Status::Failed(e), _) => (e.clone(), Some(("Try again", Button::CheckUpdates))),
                    (Status::Idle, Some(repo)) => (format!("Updates come from github.com/{repo}."), Some(("Check now", Button::CheckUpdates))),
                };
                let mut y = y - u(4);
                for line in ctx.ui.wrap(&text, u(12) as f32, col.w) {
                    y += u(17);
                    let line = ctx.ui.fit(&line, u(12) as f32, false, col.w);
                    p.text(ctx.ui, &line, col.x, y, u(12), false, INK, 190);
                }
                if let Some((label, b)) = button {
                    let r = Rect::new(col.x, y + u(12), ctx.ui.width(label, u(12) as f32, false) + u(28), u(30));
                    p.button(ctx.ui, r, label, Hot::Press(b));
                    y = r.bottom();
                }
                y + u(28)
            }
            Row::Press(b, label, action) => {
                let action = if b == Button::ResetAll && self.sure { "Click again to reset" } else { action };
                p.dim = match b {
                    Button::PlayOpening => !ctx.s.on(Id::Splash),
                    _ => false,
                };
                let w = ctx.ui.width(action, u(12) as f32, false) + u(24);
                let r = Rect::new(col.right() - w, y, w, u(28));
                let label = ctx.ui.fit(label, u(13) as f32, false, col.w - w - u(8));
                p.text(ctx.ui, &label, col.x, p.middle(r, u(13)), u(13), false, INK, p.ink());
                p.button(ctx.ui, r, action, Hot::Press(b));
                p.dim = false;
                y + u(44)
            }
            Row::Themes => {
                p.text(ctx.ui, "Theme", col.x, y + u(14), u(13), false, INK, 255);
                let themes: Vec<[u32; 22]> = THEMES.into_iter().chain(ctx.s.custom()).collect();
                let Kind::Choice(_, names) = def(Id::Theme).kind else { return y };
                let gap = u(8);
                let cols = if col.w >= u(300) { 4 } else { 3 };
                let w = (col.w - gap * (cols - 1)) / cols;
                let (h, step) = (u(44), u(66));
                for (i, theme) in themes.iter().enumerate() {
                    let r = Rect::new(col.x + (i as i32 % cols) * (w + gap), y + u(24) + (i as i32 / cols) * step, w, h);
                    p.item(Rect::new(r.x, r.y, w, step - u(4)), Hot::Theme(i));
                    let on = ctx.s.int(Id::Theme) == i as i32;
                    p.c.round(r, u(6), theme[0], 255);
                    let lit = p.lit(Hot::Theme(i));
                    p.c.outline(r, u(6), INK, if on { 255 } else if lit { 150 } else { 50 });
                    if on {
                        p.c.outline(r.inset(1), u(5), INK, 255);
                    }
                    p.text(ctx.ui, "Aa", r.x + u(9), p.middle(r, u(14)), u(14), true, theme[1], 255);
                    for (k, c) in [theme[7], theme[8], theme[10]].into_iter().enumerate() {
                        let cx = (r.right() - u(12) - k as i32 * u(10)) as f32;
                        p.c.dot(cx, (r.y + h / 2) as f32, u(3) as f32, c, 1.0, Mix::Over);
                    }
                    p.ring(r, Hot::Theme(i), u(6));
                    p.text(ctx.ui, names[i], r.x + 1, r.bottom() + u(13), u(11), on, INK, if on || lit { 255 } else { 160 });
                }
                let lines = (themes.len() as i32 + cols - 1) / cols;
                y + u(24) + lines * step + u(8)
            }
            Row::Palette => {
                p.text(ctx.ui, "Program palette", col.x, y + u(14), u(13), false, INK, 255);
                p.text(ctx.ui, "The sixteen colors programs pick from.", col.x, y + u(31), u(11), false, INK, 140);
                let gap = u(6);
                let w = (col.w - gap * 7) / 8;
                let mut y = y + u(40);
                for (i, id) in THEME_IDS[6..].iter().enumerate() {
                    let r = Rect::new(col.x + (i as i32 % 8) * (w + gap), y + (i as i32 / 8) * u(30), w, u(24));
                    p.item(r, Hot::Swatch(*id));
                    p.c.round(r, u(5), ctx.s.color(*id), 255);
                    let on = self.picker == Some(*id);
                    p.c.outline(r, u(5), INK, if on { 255 } else if p.lit(Hot::Swatch(*id)) { 200 } else { 50 });
                    p.ring(r, Hot::Swatch(*id), u(5));
                }
                y += u(64);
                if let Some(id) = self.picker.filter(|id| THEME_IDS[6..].contains(id)) {
                    p.text(ctx.ui, def(id).label, col.x, y + u(8), u(12), false, INK, 200);
                    self.reset_icon(ctx, p, id, Rect::new(col.right() - u(18), y - u(5), u(18), u(18)));
                    y = self.color_picker(ctx, p, id, col, y + u(18));
                }
                y + u(12)
            }
            Row::Preview => {
                let r = Rect::new(col.x, y, col.w, u(64).max(ctx.cell.1 as i32 + u(16)));
                self.preview(ctx, p, r);
                r.bottom() + u(18)
            }
            Row::Set(id) => self.setting(ctx, p, id, col, y, anchor),
        }
    }

    fn reset_icon(&mut self, ctx: &mut Ctx, p: &mut Painter, id: Id, r: Rect) {
        if ctx.s.modified(id) {
            p.item(r, Hot::Reset(id));
            p.hover_box(r, Hot::Reset(id), r.w / 4);
            p.undo(r, p.bright(Hot::Reset(id)));
            p.ring(r, Hot::Reset(id), r.w / 4);
        }
    }

    fn setting(&mut self, ctx: &mut Ctx, p: &mut Painter, id: Id, col: Rect, y: i32, anchor: &mut Option<Rect>) -> i32 {
        let scale = scale_for(ctx.s, &ctx.frame);
        let u = |n: i32| (n as f32 * scale) as i32;
        let d = def(id);
        p.dim = !ctx.s.enabled(id);
        let label_w = ctx.ui.width(d.label, u(13) as f32, false);
        p.text(ctx.ui, d.label, col.x, y + u(14), u(13), false, INK, p.ink());
        let reset = Rect::new(col.x + label_w + u(5), y + u(1), u(18), u(18));
        self.reset_icon(ctx, p, id, reset);

        // The control decides how much room the help text gets.
        let room = match d.kind {
            Kind::Toggle(_) => col.w - u(52),
            Kind::Color(_) => col.w - u(110),
            _ => col.w,
        };
        let mut below = y + u(18);
        for line in ctx.ui.wrap(d.help, u(11) as f32, room) {
            below += u(14);
            p.text(ctx.ui, &line, col.x, below, u(11), false, INK, if p.dim { 70 } else { 140 });
        }
        // Why it cannot be used.
        if let Some(needs) = d.needs.filter(|_| p.dim) {
            for line in ctx.ui.wrap(&format!("Turn on {} to change this.", def(needs).label), u(11) as f32, room) {
                below += u(14);
                p.text(ctx.ui, &line, col.x, below, u(11), false, INK, 140);
            }
        }
        let end = match d.kind {
            Kind::Toggle(_) => {
                let r = Rect::new(col.right() - u(38), y, u(38), u(22));
                let on = ctx.s.on(id);
                // The whole row can be clicked, apart from the reset arrow.
                let row = Rect::new(col.x, y - u(4), col.w, (below - y).max(u(22)) + u(8));
                p.item(row, Hot::Toggle(id));
                if ctx.s.modified(id) {
                    p.item(reset, Hot::Reset(id));
                }
                let lit = p.lit(Hot::Toggle(id));
                p.c.round(r, r.h / 2, if on { INK } else { 0x2c2c2c }, p.ink());
                p.c.outline(r, r.h / 2, INK, if p.dim { 30 } else if lit { 200 } else if on { 255 } else { 90 });
                let knob = (r.h / 2 - u(4)) as f32;
                let cx = if on { r.right() - r.h / 2 } else { r.x + r.h / 2 } as f32;
                p.c.dot(cx, (r.y + r.h / 2) as f32, knob, if on { PAPER } else { 0xb0b0b0 }, p.ink() as f32 / 255.0, Mix::Over);
                p.ring(r, Hot::Toggle(id), r.h / 2);
                below.max(y + u(22))
            }
            Kind::Slider(_, min, max, _, unit) => {
                let value = format!("{}{unit}", ctx.s.int(id));
                let w = u(76);
                let r = Rect::new(col.right() - w, y - u(3), w, u(22));
                p.item(r, Hot::Number(id));
                if self.editing(FieldFor::Number(id)).is_some() {
                    p.c.round(r, u(5), 0x1c1c1c, 255);
                    p.c.outline(r, u(5), INK, 220);
                    self.field_text(ctx, p, Rect::new(r.x + u(8), r.y, r.w - u(12), r.h), FieldFor::Number(id), "", "", u(12));
                } else {
                    p.hover_box(r, Hot::Number(id), u(5));
                    let tw = ctx.ui.width(&value, u(12) as f32, false);
                    p.text(ctx.ui, &value, r.right() - tw - u(4), p.middle(r, u(12)), u(12), false, INK, p.ink());
                }
                p.ring(r, Hot::Number(id), u(5));
                let track = Rect::new(col.x, below + u(14), col.w, u(4));
                p.item(Rect::new(track.x - u(6), track.y - u(10), track.w + u(12), u(24)), Hot::Slider(id));
                let k = (ctx.s.int(id) - min) as f32 / (max - min) as f32;
                let knob = u(7);
                let cx = track.x + knob + ((track.w - 2 * knob) as f32 * k) as i32;
                p.c.round(track, u(2), 0x333333, 255);
                p.c.round(Rect::new(track.x, track.y, cx - track.x, track.h), u(2), INK, p.ink());
                let cy = (track.y + track.h / 2) as f32;
                let grow = if p.lit(Hot::Slider(id)) { u(1) } else { 0 };
                p.c.dot(cx as f32, cy, (knob + grow) as f32, if p.dim { 0x555555 } else { INK }, 1.0, Mix::Over);
                p.ring(Rect::new(cx - u(11), cy as i32 - u(11), u(22), u(22)), Hot::Slider(id), u(11));
                track.bottom() + u(8)
            }
            Kind::Choice(_, options) => {
                let gap = u(2);
                let r = Rect::new(col.x, below + u(8), col.w, u(30));
                p.c.round(r, u(7), 0x1f1f1f, 255);
                let w = (r.w - gap * 2) / options.len() as i32;
                for (i, option) in options.iter().enumerate() {
                    let b = Rect::new(r.x + gap + i as i32 * w, r.y + gap, w, r.h - 2 * gap);
                    p.item(b, Hot::Option(id, i));
                    let on = ctx.s.int(id) == i as i32;
                    if on {
                        p.c.round(b, u(6), INK, p.ink());
                    } else {
                        p.hover_box(b, Hot::Option(id, i), u(6));
                    }
                    p.ring(b, Hot::Option(id, i), u(6));
                    let text = ctx.ui.fit(option, u(12) as f32, on, b.w - u(4));
                    let tw = ctx.ui.width(&text, u(12) as f32, on);
                    let a = if on { 255 } else { p.bright(Hot::Option(id, i)) };
                    p.text(ctx.ui, &text, b.x + (b.w - tw) / 2, p.middle(b, u(12)), u(12), on, if on { PAPER } else { INK }, a);
                }
                r.bottom()
            }
            Kind::Font(_) => {
                let r = Rect::new(col.x, below + u(8), col.w, u(32));
                p.item(r, Hot::Drop(id));
                p.c.round(r, u(7), 0x1c1c1c, 255);
                p.c.outline(r, u(7), INK, if p.lit(Hot::Drop(id)) { 150 } else { 50 });
                p.ring(r, Hot::Drop(id), u(7));
                let name = ctx.ui.fit(ctx.s.text(id), u(13) as f32, false, r.w - u(40));
                p.text(ctx.ui, &name, r.x + u(10), p.middle(r, u(13)), u(13), false, INK, 255);
                p.chevron(r.right() - u(16), r.y + r.h / 2, u(4) as f32, 180);
                if self.drop.as_ref().is_some_and(|d| d.id == id) {
                    *anchor = Some(r);
                }
                let mut end = r.bottom();
                if self.missing.as_deref() == Some(ctx.s.text(id)) {
                    for line in ctx.ui.wrap("This font is not installed, so another is shown instead.", u(11) as f32, col.w) {
                        end += u(16);
                        p.text(ctx.ui, &line, col.x, end, u(11), false, INK, 190);
                    }
                }
                end
            }
            Kind::Color(_) => {
                let r = Rect::new(col.right() - u(100), y - u(2), u(100), u(26));
                p.item(r, Hot::Swatch(id));
                p.hover_box(r, Hot::Swatch(id), u(6));
                let chip = Rect::new(r.right() - u(34), r.y + u(3), u(30), u(20));
                p.c.round(chip, u(5), ctx.s.color(id), 255);
                p.c.outline(chip, u(5), INK, if self.picker == Some(id) { 255 } else { 90 });
                let hex = format!("#{:06x}", ctx.s.color(id));
                let tw = ctx.ui.width(&hex, u(12) as f32, false);
                p.text(ctx.ui, &hex, chip.x - tw - u(8), p.middle(r, u(12)), u(12), false, INK, p.ink().min(170));
                p.ring(r, Hot::Swatch(id), u(6));
                let mut end = below.max(y + u(24));
                if self.picker == Some(id) && !p.dim {
                    end = self.color_picker(ctx, p, id, col, end + u(8));
                }
                end
            }
            Kind::Text(_, hint) => {
                let r = Rect::new(col.x, below + u(8), col.w, u(32));
                p.item(r, Hot::Text(id));
                let editing = self.editing(FieldFor::Text(id)).is_some();
                p.c.round(r, u(7), 0x1c1c1c, 255);
                p.c.outline(r, u(7), INK, if editing { 220 } else if p.lit(Hot::Text(id)) { 150 } else { 50 });
                p.ring(r, Hot::Text(id), u(7));
                let inner = Rect::new(r.x + u(10), r.y, r.w - u(20), r.h);
                let value = ctx.s.text(id).to_string();
                self.field_text(ctx, p, inner, FieldFor::Text(id), &value, hint, u(13));
                r.bottom()
            }
        };
        p.dim = false;
        end + u(20)
    }

    fn color_picker(&mut self, ctx: &mut Ctx, p: &mut Painter, id: Id, col: Rect, y: i32) -> i32 {
        let scale = scale_for(ctx.s, &ctx.frame);
        let u = |n: i32| (n as f32 * scale) as i32;
        let color = ctx.s.color(id);
        // The hue is kept while dragging through greys, which have none of their own.
        if from_hsv(self.hsv) != color {
            let (h, s, v) = to_hsv(color);
            self.hsv = (if s > 0.0 { h } else { self.hsv.0 }, s, v);
        }
        let (h, s, v) = self.hsv;
        let sq = Rect::new(col.x, y, col.w, u(110));
        p.item(sq, Hot::Square(id));
        if p.drawing {
            let pure = from_hsv((h, 1.0, 1.0));
            p.c.each(sq, |px, x, y| {
                let sat = (x - sq.x) as f32 / (sq.w - 1).max(1) as f32;
                let val = 1.0 - (y - sq.y) as f32 / (sq.h - 1).max(1) as f32;
                let f = |sh: u32| (((pure >> sh & 255) as f32 * sat + 255.0 * (1.0 - sat)) * val) as u32;
                *px = f(16) << 16 | f(8) << 8 | f(0);
            });
            p.c.outline(sq, 0, INK, 60);
            let (cx, cy) = (sq.x as f32 + s * (sq.w - 1) as f32, sq.y as f32 + (1.0 - v) * (sq.h - 1) as f32);
            p.c.dot(cx, cy, u(6) as f32, 0x000000, 1.0, Mix::Over);
            p.c.dot(cx, cy, u(5) as f32, 0xffffff, 1.0, Mix::Over);
            p.c.dot(cx, cy, u(3) as f32, color, 1.0, Mix::Over);
        }
        let bar = Rect::new(col.x, sq.bottom() + u(8), col.w, u(14));
        p.item(bar, Hot::Hue(id));
        if p.drawing {
            p.c.each(bar, |px, x, _| *px = from_hsv(((x - bar.x) as f32 / bar.w as f32 * 360.0, 1.0, 1.0)));
            let cx = bar.x + (h / 360.0 * (bar.w - 1) as f32) as i32;
            p.c.fill(Rect::new(cx - u(2) - 1, bar.y - 2, u(4) + 2, bar.h + 4), 0x000000);
            p.c.fill(Rect::new(cx - u(2), bar.y - 1, u(4), bar.h + 2), 0xffffff);
        }
        let line = Rect::new(col.x, bar.bottom() + u(8), col.w, u(28));
        let hex = Rect::new(line.x, line.y, u(84), line.h);
        p.item(hex, Hot::Hex(id));
        let editing = self.editing(FieldFor::Hex(id)).is_some();
        p.c.round(hex, u(6), 0x1c1c1c, 255);
        p.c.outline(hex, u(6), INK, if editing { 220 } else { 60 });
        p.ring(hex, Hot::Hex(id), u(6));
        let inner = Rect::new(hex.x + u(8), hex.y, hex.w - u(12), hex.h);
        self.field_text(ctx, p, inner, FieldFor::Hex(id), &format!("#{color:06x}"), "#", u(12));
        let shades = [0x000000, 0x0a0a0a, 0x3d3d3d, 0x808080, 0xc0c0c0, 0xffffff];
        let side = u(20);
        for (i, shade) in shades.into_iter().enumerate() {
            let x = hex.right() + u(10) + i as i32 * (side + u(6));
            if x + side > col.right() {
                break;
            }
            let r = Rect::new(x, line.y + (line.h - side) / 2, side, side);
            p.item(r, Hot::Shade(id, shade));
            p.c.round(r, u(5), shade, 255);
            p.c.outline(r, u(5), INK, if p.lit(Hot::Shade(id, shade)) { 255 } else { 70 });
        }
        line.bottom()
    }

    /// A little terminal that types by itself, to show off the cursor.
    fn preview(&mut self, ctx: &mut Ctx, p: &mut Painter, r: Rect) {
        let s = ctx.s;
        let start = *self.demo_start.get_or_insert(ctx.now);
        p.c.round(r, 8, s.color(Id::Background), 255);
        p.c.outline(r, 8, INK, 60);
        if !p.drawing {
            return;
        }
        let text = "the quick brown fox";
        let (cw, ch) = (ctx.cell.0 as i32, ctx.cell.1 as i32);
        let fit = ((r.w - 32) / cw).clamp(1, text.len() as i32) as usize;
        // Type it out, wait, jump back to the start, and go again.
        let ms = ctx.now.saturating_duration_since(start).as_millis() as u64;
        let period = fit as u64 * 130 + 1700;
        let at = ms % period;
        let typed = if at < 400 { 0 } else { (((at - 400) / 130) as usize).min(fit) };
        let (x, y) = (r.x + 16, r.y + (r.h - ch) / 2);
        let px = (ch as f32 * 0.7).min(22.0);
        let color = s.color(Id::Foreground);
        for (i, c) in text.chars().take(typed).enumerate() {
            let c = c.to_string();
            let w = ctx.ui.width(&c, px, false);
            ctx.ui.draw(p.c, &c, x + i as i32 * cw + (cw - w) / 2, y + ch * 3 / 4, px, false, color, 255);
        }
        let shape = [Shape::Beam, Shape::Block, Shape::Underline][s.int(Id::CursorShape) as usize];
        let size = s.px(Id::CursorSize);
        let half = cursor::half(shape, ctx.cell, size);
        self.demo.go((x + typed as i32 * cw) as f32, y as f32, half, true, s, ctx.now);
        self.demo.step(half, s, ctx.now);
        let old = p.c.clip;
        p.c.clip = old.intersect(r.inset(1));
        if s.on(Id::Trail) {
            self.demo.trail.draw(p.c, &Look::new(s, half), ctx.now);
        }
        if let Some((px, py)) = self.demo.pos() {
            let since = if at < 400 { at } else { at.saturating_sub(400 + fit as u64 * 130) };
            let alpha = if typed > 0 && typed < fit { 1.0 } else { cursor::blink(s, Duration::from_millis(since)).0 };
            cursor::draw(p.c, &[], shape, cursor::shape_rect(shape, px, py, ctx.cell, size), s, alpha);
        }
        p.c.clip = old;
    }

    fn dropdown(&mut self, ctx: &mut Ctx, p: &mut Painter, anchor: Option<Rect>, view: Rect) {
        let scale = scale_for(ctx.s, &ctx.frame);
        let u = |n: i32| (n as f32 * scale) as i32;
        let (Some(d), Some(a)) = (&mut self.drop, anchor) else { return };
        let line = u(28);
        let total = d.options.len() as i32 * line;
        let below = view.bottom() - a.bottom() - u(8);
        let above = a.y - view.y - u(8);
        let up = below < line * 3 && above > below;
        let h = total.min(line * 8).min(if up { above } else { below }).max(line);
        let y = if up { a.y - h - u(4) } else { a.bottom() + u(4) };
        let r = Rect::new(a.x, y, a.w, h);
        d.scroll = d.scroll.clamp(0, (total - h).max(0));
        p.item(r, Hot::DropList);
        p.c.fill(r.inset(-1), 0x555555);
        p.c.fill(r, 0x161616);
        let outer = (p.clip, p.c.clip);
        p.clip = r;
        p.c.clip = p.c.clip.intersect(r);
        for (i, option) in d.options.iter().enumerate() {
            let o = Rect::new(r.x, r.y + i as i32 * line - d.scroll, r.w, line);
            p.item(o, Hot::DropItem(i));
            let on = option == ctx.s.text(d.id);
            if i == d.at {
                p.c.fill(o, 0x2e2e2e);
            }
            p.hover_box(o, Hot::DropItem(i), 0);
            let text = ctx.ui.fit(option, u(13) as f32, on, o.w - u(20));
            p.text(ctx.ui, &text, o.x + u(10), p.middle(o, u(13)), u(13), on, INK, 255);
        }
        (p.clip, p.c.clip) = outer;
        if total > h {
            let th = (h * h / total).max(u(16));
            let ty = r.y + (h - th) * d.scroll / (total - h);
            p.c.round(Rect::new(r.right() - u(5), ty, u(4), th), u(2), INK, 110);
        }
    }

    // ---- drawing ----

    pub fn draw(&mut self, ctx: &mut Ctx, canvas: &mut Canvas) {
        if !matches!(self.section, Section::Cursor | Section::Trail) || !self.query.is_empty() {
            self.demo_start = None;
        }
        self.run(ctx, Some(canvas));
    }

    // ---- input ----

    fn at(&mut self, ctx: &mut Ctx, x: i32, y: i32) -> Option<(Hot, Rect)> {
        self.run(ctx, None).iter().rev().find(|i| i.rect.contains(x, y)).map(|i| (i.hot, i.rect))
    }

    /// Returns whether the pointer is over the menu.
    pub fn hover(&mut self, ctx: &mut Ctx, x: i32, y: i32) -> bool {
        let hit = self.at(ctx, x, y);
        self.hover = hit.map(|h| h.0);
        hit.is_some()
    }

    /// Whether the pointer is over something that takes typing.
    pub fn over_text(&self) -> bool {
        matches!(self.hover, Some(Hot::Search | Hot::Text(_) | Hot::Hex(_) | Hot::Number(_)))
    }

    pub fn over_button(&self) -> bool {
        !matches!(self.hover, None | Some(Hot::Panel | Hot::DropList)) && !self.over_text()
    }

    pub fn press(&mut self, ctx: &mut Ctx, s: &mut Settings, x: i32, y: i32) -> Vec<Action> {
        let Some((hot, rect)) = self.at(ctx, x, y) else {
            return vec![];
        };
        self.focus = None;
        let mut actions = vec![];
        // Clicking anywhere else finishes what was being typed.
        let keeps = match (&self.field, hot) {
            (Some(f), Hot::Search) => f.what == FieldFor::Search,
            (Some(f), Hot::Number(id)) => f.what == FieldFor::Number(id),
            (Some(f), Hot::Hex(id)) => f.what == FieldFor::Hex(id),
            (Some(f), Hot::Text(id)) => f.what == FieldFor::Text(id),
            _ => false,
        };
        if !keeps {
            actions.extend(self.commit(s));
        } else {
            return actions;
        }
        if self.drop.is_some() && !matches!(hot, Hot::DropItem(_) | Hot::DropList) {
            self.drop = None;
            return actions;
        }
        if hot != Hot::Press(Button::ResetAll) {
            self.sure = false;
        }
        match hot {
            Hot::Slider(_) | Hot::Square(_) | Hot::Hue(_) | Hot::Scrollbar => {
                let usable = match hot {
                    Hot::Slider(id) | Hot::Square(id) | Hot::Hue(id) => s.enabled(id),
                    _ => true,
                };
                if usable {
                    self.drag = Some((hot, rect, self.scale));
                    actions.extend(self.drag(s, x, y));
                }
            }
            Hot::Panel => actions.push(Action::Move),
            hot => actions.extend(self.activate(s, hot)),
        }
        actions
    }

    /// The geometry from when it was grabbed is used throughout, so that a slider
    /// which resizes or moves the menu cannot fight the pointer.
    pub fn drag(&mut self, s: &mut Settings, x: i32, y: i32) -> Vec<Action> {
        match self.drag {
            Some((hot, rect, scale)) => self.drag_to(s, hot, rect, scale, x, y),
            None => vec![],
        }
    }

    pub fn release(&mut self) {
        self.drag = None;
    }

    fn drag_to(&mut self, s: &mut Settings, hot: Hot, r: Rect, scale: f32, x: i32, y: i32) -> Vec<Action> {
        let fx = (x - r.x) as f32 / (r.w - 1).max(1) as f32;
        match hot {
            Hot::Slider(id) => {
                // The same measurements the slider was drawn with.
                let (edge, knob) = ((6.0 * scale) as i32, (7.0 * scale) as i32);
                let k = (x - r.x - edge - knob) as f32 / (r.w - 2 * edge - 2 * knob).max(1) as f32;
                let Kind::Slider(_, min, max, step, _) = def(id).kind else { return vec![] };
                let steps = (k.clamp(0.0, 1.0) * (max - min) as f32 / step as f32).round() as i32;
                changed(s.set(id, Value::Int((min + steps * step).min(max))))
            }
            Hot::Square(id) => {
                let fy = (y - r.y) as f32 / (r.h - 1).max(1) as f32;
                self.hsv = (self.hsv.0, fx.clamp(0.0, 1.0), 1.0 - fy.clamp(0.0, 1.0));
                changed(s.set(id, Value::Color(from_hsv(self.hsv))))
            }
            Hot::Hue(id) => {
                self.hsv.0 = (fx.clamp(0.0, 1.0) * 360.0).min(359.99);
                // On a grey, pick a color outright; a hue alone would change nothing visible.
                if self.hsv.1 < 0.02 {
                    self.hsv.1 = 0.7;
                }
                if self.hsv.2 < 0.02 {
                    self.hsv.2 = 0.9;
                }
                changed(s.set(id, Value::Color(from_hsv(self.hsv))))
            }
            Hot::Scrollbar => {
                let most = (self.content - self.view).max(0);
                let thumb = (r.h as i64 * self.view as i64 / self.content.max(1) as i64) as i32;
                let k = (y - r.y - thumb / 2) as f32 / (r.h - thumb).max(1) as f32;
                self.scroll = ((k * most as f32) as i32).clamp(0, most);
                vec![]
            }
            _ => vec![],
        }
    }

    fn activate(&mut self, s: &mut Settings, hot: Hot) -> Vec<Action> {
        let usable = |s: &Settings, id: Id| s.enabled(id);
        match hot {
            Hot::Close => return vec![Action::Close],
            Hot::Search => {
                let text = self.query.clone();
                self.edit(FieldFor::Search, &text);
            }
            Hot::ClearSearch => {
                self.query.clear();
                self.field = None;
                self.scroll = 0;
            }
            Hot::Tab(section) => {
                self.section = section;
                self.query.clear();
                self.scroll = 0;
                self.picker = None;
                self.demo = Motion::default();
                self.demo_start = None;
            }
            Hot::Press(Button::ResetAll) => {
                if !self.sure {
                    self.sure = true;
                    return vec![];
                }
                self.sure = false;
                let mut all = s.set(Id::Theme, default_value(Id::Theme));
                for d in DEFS.iter().filter(|d| d.id != Id::Theme) {
                    all.extend(s.reset(d.id));
                }
                return changed(all);
            }
            Hot::Press(b) => return vec![Action::Press(b)],
            Hot::Toggle(id) if usable(s, id) => return changed(s.set(id, Value::Bool(!s.on(id)))),
            Hot::Option(id, i) if usable(s, id) => return changed(s.set(id, Value::Int(i as i32))),
            Hot::Number(id) if usable(s, id) => self.edit(FieldFor::Number(id), &s.int(id).to_string()),
            Hot::Text(id) if usable(s, id) => {
                let text = s.text(id).to_string();
                self.edit(FieldFor::Text(id), &text);
            }
            Hot::Hex(id) => self.edit(FieldFor::Hex(id), &format!("#{:06x}", s.color(id))),
            Hot::Swatch(id) if usable(s, id) => {
                self.picker = if self.picker == Some(id) { None } else { Some(id) };
                self.hsv = to_hsv(s.color(id));
            }
            Hot::Shade(id, shade) => return changed(s.set(id, Value::Color(shade))),
            Hot::Theme(i) => return changed(s.set(Id::Theme, Value::Int(i as i32))),
            Hot::Reset(id) => return changed(s.reset(id)),
            Hot::Drop(id) => {
                let mut options = self.families.clone();
                let current = s.text(id).to_string();
                if !options.contains(&current) {
                    options.insert(0, current.clone());
                }
                let at = options.iter().position(|o| *o == current).unwrap_or(0);
                let line = (28.0 * self.scale) as i32;
                self.drop = Some(Drop { id, options, scroll: (at as i32 - 3) * line, at });
            }
            Hot::DropItem(i) => {
                if let Some(d) = self.drop.take() {
                    if let Some(name) = d.options.get(i) {
                        return changed(s.set(d.id, Value::Str(name.clone())));
                    }
                }
            }
            _ => {}
        }
        vec![]
    }

    pub fn wheel(&mut self, lines: f64) {
        let step = (lines * 16.0) as i32;
        let line = (28.0 * self.scale) as i32;
        match &mut self.drop {
            // Whole steps are clamped when the list is next laid out.
            Some(d) => d.scroll = (d.scroll - step).clamp(0, d.options.len() as i32 * line),
            None => self.scroll = (self.scroll - step).clamp(0, (self.content - self.view).max(0)),
        }
    }

    fn edit(&mut self, what: FieldFor, text: &str) {
        let text: Vec<char> = text.chars().collect();
        self.field = Some(Field { what, caret: text.len(), all: !text.is_empty(), text });
    }

    /// Applies whatever is being typed and stops editing.
    fn commit(&mut self, s: &mut Settings) -> Vec<Action> {
        let Some(f) = self.field.take() else { return vec![] };
        let text: String = f.text.iter().collect();
        match f.what {
            FieldFor::Search => vec![],
            FieldFor::Number(id) => {
                let digits: String = text.chars().filter(|c| c.is_ascii_digit() || *c == '-').collect();
                match digits.parse() {
                    Ok(n) => changed(s.set(id, Value::Int(n))),
                    Err(_) => vec![],
                }
            }
            FieldFor::Hex(id) => match parse_color(&text) {
                Some(c) => changed(s.set(id, Value::Color(c))),
                None => vec![],
            },
            FieldFor::Text(id) => changed(s.set(id, Value::Str(text.trim().to_string()))),
        }
    }

    /// Called after every edit, for fields that apply as you type.
    fn typed(&mut self, s: &mut Settings) -> Vec<Action> {
        let Some(f) = &self.field else { return vec![] };
        let text: String = f.text.iter().collect();
        match f.what {
            FieldFor::Search => {
                self.query = text;
                self.scroll = 0;
                vec![]
            }
            FieldFor::Hex(id) if text.trim_start_matches('#').len() == 6 => match parse_color(&text) {
                Some(c) => changed(s.set(id, Value::Color(c))),
                None => vec![],
            },
            _ => vec![],
        }
    }

    pub fn paste(&mut self, s: &mut Settings, text: &str) -> Vec<Action> {
        if self.field.is_none() {
            self.edit(FieldFor::Search, "");
        }
        for c in text.chars().filter(|c| !c.is_control()).take(1000) {
            self.insert(c);
        }
        self.typed(s)
    }

    fn insert(&mut self, c: char) {
        if let Some(f) = &mut self.field {
            if std::mem::take(&mut f.all) {
                f.text.clear();
                f.caret = 0;
            }
            f.text.insert(f.caret, c);
            f.caret += 1;
        }
    }

    pub fn key(&mut self, ctx: &mut Ctx, s: &mut Settings, key: Key) -> Vec<Action> {
        if self.field.is_some() {
            return self.field_key(ctx, s, key);
        }
        if self.drop.is_some() {
            return self.drop_key(s, key);
        }
        let step = (60.0 * self.scale) as i32;
        let most = (self.content - self.view).max(0);
        match key {
            Key::Escape if self.picker.is_some() => self.picker = None,
            Key::Escape if !self.query.is_empty() => {
                self.query.clear();
                self.scroll = 0;
            }
            Key::Escape => return vec![Action::Close],
            Key::Tab => self.focus_next(ctx, 1),
            Key::BackTab => self.focus_next(ctx, -1),
            Key::Enter | Key::Char(' ') if self.focus.is_some() => {
                let hot = self.focus.unwrap();
                return self.activate(s, hot);
            }
            Key::Left | Key::Right => {
                let by = if matches!(key, Key::Right) { 1 } else { -1 };
                return match self.focus {
                    Some(Hot::Slider(id)) if s.enabled(id) => {
                        let Kind::Slider(.., step, _) = def(id).kind else { return vec![] };
                        changed(s.set(id, Value::Int(s.int(id) + by * step)))
                    }
                    Some(Hot::Option(id, i)) if s.enabled(id) => {
                        let Kind::Choice(_, options) = def(id).kind else { return vec![] };
                        let next = (i as i32 + by).clamp(0, options.len() as i32 - 1);
                        self.focus = Some(Hot::Option(id, next as usize));
                        changed(s.set(id, Value::Int(next)))
                    }
                    _ => vec![],
                };
            }
            Key::Up => self.scroll = (self.scroll - step).max(0),
            Key::Down => self.scroll = (self.scroll + step).min(most),
            Key::PageUp => self.scroll = (self.scroll - self.view).max(0),
            Key::PageDown => self.scroll = (self.scroll + self.view).min(most),
            Key::Home => self.scroll = 0,
            Key::End => self.scroll = most,
            Key::Paste => return vec![Action::PasteText],
            Key::Char(c) if !c.is_whitespace() => {
                let text = self.query.clone();
                self.edit(FieldFor::Search, &text);
                if let Some(f) = &mut self.field {
                    f.all = false;
                }
                self.insert(c);
                return self.typed(s);
            }
            _ => {}
        }
        vec![]
    }

    fn field_key(&mut self, ctx: &mut Ctx, s: &mut Settings, key: Key) -> Vec<Action> {
        let Some(f) = &mut self.field else { return vec![] };
        let searching = f.what == FieldFor::Search;
        match key {
            Key::Escape if searching => {
                self.field = None;
                self.query.clear();
                self.scroll = 0;
            }
            Key::Escape => self.field = None,
            Key::Enter => return self.commit(s),
            Key::Tab | Key::BackTab => {
                self.focus = Some(match f.what {
                    FieldFor::Search => Hot::Search,
                    FieldFor::Number(id) => Hot::Number(id),
                    FieldFor::Hex(id) => Hot::Hex(id),
                    FieldFor::Text(id) => Hot::Text(id),
                });
                let actions = self.commit(s);
                self.focus_next(ctx, if matches!(key, Key::Tab) { 1 } else { -1 });
                return actions;
            }
            Key::Char(c) if !c.is_control() => {
                self.insert(c);
                return self.typed(s);
            }
            Key::Backspace | Key::Delete if f.all => {
                f.text.clear();
                (f.caret, f.all) = (0, false);
                return self.typed(s);
            }
            Key::Backspace if f.caret > 0 => {
                f.caret -= 1;
                f.text.remove(f.caret);
                return self.typed(s);
            }
            Key::Delete if f.caret < f.text.len() => {
                f.text.remove(f.caret);
                return self.typed(s);
            }
            Key::Left => {
                f.caret = if f.all { 0 } else { f.caret.saturating_sub(1) };
                f.all = false;
            }
            Key::Right => {
                f.caret = if f.all { f.text.len() } else { (f.caret + 1).min(f.text.len()) };
                f.all = false;
            }
            Key::Home => (f.caret, f.all) = (0, false),
            Key::End => (f.caret, f.all) = (f.text.len(), false),
            Key::SelectAll => (f.caret, f.all) = (f.text.len(), true),
            Key::Copy => return vec![Action::CopyText(f.text.iter().collect())],
            Key::Paste => return vec![Action::PasteText],
            _ => {}
        }
        vec![]
    }

    fn drop_key(&mut self, s: &mut Settings, key: Key) -> Vec<Action> {
        let line = (28.0 * self.scale) as i32;
        let Some(d) = &mut self.drop else { return vec![] };
        let last = d.options.len().saturating_sub(1);
        match key {
            Key::Up => d.at = d.at.saturating_sub(1),
            Key::Down => d.at = (d.at + 1).min(last),
            Key::Home => d.at = 0,
            Key::End => d.at = last,
            Key::Enter | Key::Char(' ') => {
                let at = d.at;
                return self.activate(s, Hot::DropItem(at));
            }
            Key::Escape | Key::Tab | Key::BackTab => {
                self.drop = None;
                return vec![];
            }
            _ => return vec![],
        }
        d.scroll = d.scroll.clamp((d.at as i32 - 6) * line, d.at as i32 * line).max(0);
        vec![]
    }

    fn focus_next(&mut self, ctx: &mut Ctx, by: i32) {
        let mut stops: Vec<Hot> = vec![];
        for item in self.run(ctx, None) {
            let stop = match item.hot {
                Hot::Panel | Hot::Scrollbar | Hot::DropList | Hot::DropItem(_) => false,
                Hot::Square(_) | Hot::Hue(_) | Hot::Shade(..) | Hot::ClearSearch => false,
                Hot::Option(id, i) => ctx.s.int(id) == i as i32 && ctx.s.enabled(id),
                Hot::Toggle(id) | Hot::Slider(id) | Hot::Number(id) | Hot::Text(id) | Hot::Swatch(id) => ctx.s.enabled(id),
                _ => true,
            };
            if stop && !stops.contains(&item.hot) {
                stops.push(item.hot);
            }
        }
        if stops.is_empty() {
            return;
        }
        let n = stops.len() as i32;
        let next = match self.focus.and_then(|f| stops.iter().position(|s| *s == f)) {
            Some(i) => (i as i32 + by).rem_euclid(n),
            None if by > 0 => 0,
            None => n - 1,
        };
        self.focus = Some(stops[next as usize]);
        self.reveal = true;
        // Lay out once now so that the scroll position is right before drawing.
        self.run(ctx, None);
    }
}

/// The chosen menu size, or whatever fits, so that the menu can always be used to undo it.
fn scale_for(s: &Settings, frame: &Frame) -> f32 {
    let inside = frame.inside();
    (s.frac(Id::MenuScale) * s.scale).min(inside.w as f32 / 300.0).min(inside.h as f32 / 230.0).max(0.4)
}

fn changed(ids: Vec<Id>) -> Vec<Action> {
    if ids.is_empty() { vec![] } else { vec![Action::Changed(ids)] }
}

struct Painter<'a, 'b> {
    c: &'a mut Canvas<'b>,
    items: Vec<Item>,
    hover: Option<Hot>,
    focus: Option<Hot>,
    scale: f32,
    drawing: bool,
    /// Things outside this cannot be clicked.
    clip: Rect,
    dim: bool,
}

impl Painter<'_, '_> {
    fn item(&mut self, rect: Rect, hot: Hot) {
        // Focus needs to find things that are scrolled out of view, so empty ones are kept.
        self.items.push(Item { rect: rect.intersect(self.clip), whole: rect, hot });
    }
    fn ink(&self) -> u32 {
        if self.dim { 80 } else { 255 }
    }
    fn lit(&self, hot: Hot) -> bool {
        !self.dim && self.hover == Some(hot)
    }
    fn bright(&self, hot: Hot) -> u32 {
        if self.dim {
            80
        } else if self.hover == Some(hot) {
            255
        } else {
            185
        }
    }
    fn hover_box(&mut self, r: Rect, hot: Hot, radius: i32) {
        if self.lit(hot) {
            self.c.round(r, radius, INK, 28);
        }
    }
    /// Shows where the keyboard is.
    fn ring(&mut self, r: Rect, hot: Hot, radius: i32) {
        if self.focus == Some(hot) {
            let gap = (2.0 * self.scale) as i32;
            self.c.outline(r.inset(-gap), radius + gap, INK, 255);
            self.c.outline(r.inset(-gap - 1), radius + gap + 1, INK, 120);
        }
    }
    /// The baseline that centers text of this size in a box.
    fn middle(&self, r: Rect, size: i32) -> i32 {
        r.y + (r.h + size * 7 / 10) / 2
    }
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, ui: &mut UiFont, text: &str, x: i32, baseline: i32, size: i32, bold: bool, color: u32, a: u32) {
        let visible = baseline + size > self.c.clip.y && baseline - 2 * size < self.c.clip.bottom();
        if self.drawing && visible {
            ui.draw(self.c, text, x, baseline, size as f32, bold, color, a);
        }
    }
    fn button(&mut self, ui: &mut UiFont, r: Rect, label: &str, hot: Hot) {
        self.item(r, hot);
        let radius = (6.0 * self.scale) as i32;
        let size = (12.0 * self.scale) as i32;
        let lit = self.lit(hot);
        self.c.round(r, radius, if lit { INK } else { 0x222222 }, 255);
        self.c.outline(r, radius, INK, if self.dim { 25 } else { 60 });
        self.ring(r, hot, radius);
        let label = ui.fit(label, size as f32, false, r.w - 4);
        let w = ui.width(&label, size as f32, false);
        let (color, a) = if lit { (PAPER, 255) } else { (INK, self.ink()) };
        self.text(ui, &label, r.x + (r.w - w) / 2, self.middle(r, size), size, false, color, a);
    }
    fn stroke(&mut self, path: &Vec<Command>, a: u32) {
        if self.drawing {
            let mut stroke = Stroke::new(1.6 * self.scale);
            stroke.cap(Cap::Round);
            let k = a as f32 / 255.0;
            self.c.path(path, stroke, Transform::IDENTITY, INK, Mix::Over, |_, _| k);
        }
    }
    fn cross(&mut self, r: Rect, n: f32, _color: u32, a: u32) {
        let (x, y) = (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0);
        let mut path: Vec<Command> = Vec::new();
        path.move_to([x - n, y - n]).line_to([x + n, y + n]).move_to([x + n, y - n]).line_to([x - n, y + n]);
        self.stroke(&path, a);
    }
    fn magnifier(&mut self, x: f32, y: f32, n: f32, a: u32) {
        let mut path: Vec<Command> = Vec::new();
        path.add_circle([x, y], n);
        path.move_to([x + n * 0.8, y + n * 0.8]).line_to([x + n * 1.7, y + n * 1.7]);
        self.stroke(&path, a);
    }
    fn chevron(&mut self, x: i32, y: i32, n: f32, a: u32) {
        let (x, y) = (x as f32, y as f32);
        let mut path: Vec<Command> = Vec::new();
        path.move_to([x - n, y - n / 2.0]).line_to([x, y + n / 2.0]).line_to([x + n, y - n / 2.0]);
        self.stroke(&path, a);
    }
    /// A curved arrow pointing back.
    fn undo(&mut self, r: Rect, a: u32) {
        let (x, y, n) = (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0, r.w as f32 * 0.24);
        let mut path: Vec<Command> = Vec::new();
        for i in 0..=14 {
            let t = (200.0f32 + i as f32 * 20.0).to_radians();
            let p = [x + t.cos() * n, y + t.sin() * n];
            if i == 0 { path.move_to(p) } else { path.line_to(p) };
        }
        let t = 200.0f32.to_radians();
        let (tx, ty) = (x + t.cos() * n, y + t.sin() * n);
        path.move_to([tx - n * 0.3, ty - n]).line_to([tx, ty]).line_to([tx + n, ty - n * 0.2]);
        self.stroke(&path, a);
    }
}

/// Hue in degrees, then saturation and value from 0 to 1.
fn to_hsv(c: u32) -> (f32, f32, f32) {
    let (r, g, b) = ((c >> 16 & 255) as f32 / 255.0, (c >> 8 & 255) as f32 / 255.0, (c & 255) as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max > 0.0 { d / max } else { 0.0 }, max)
}

fn from_hsv((h, s, v): (f32, f32, f32)) -> u32 {
    let f = |n: f32| {
        let k = (n + h / 60.0).rem_euclid(6.0);
        let c = v - v * s * k.min(4.0 - k).clamp(0.0, 1.0);
        (c * 255.0).round() as u32
    };
    f(5.0) << 16 | f(3.0) << 8 | f(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bench {
        panel: Panel,
        s: Settings,
        ui: UiFont,
        frame: Frame,
        now: Instant,
        buf: Vec<u32>,
        update: Status,
    }

    impl Bench {
        fn new(w: usize, h: usize) -> Bench {
            let mut panel = Panel::new();
            panel.set_fonts((0..30).map(|i| format!("Font {i}")).collect());
            panel.open();
            let frame = Frame { w, h, border: 2, padding: 28 };
            Bench { panel, s: Settings::default(), ui: UiFont::new(), frame, now: Instant::now(), buf: vec![0x777777; w * h], update: Status::Idle }
        }
        fn with<T>(&mut self, f: impl FnOnce(&mut Panel, &mut Ctx, &mut Settings) -> T) -> T {
            let shown = self.s.clone();
            let mut ctx = Ctx { s: &shown, ui: &mut self.ui, frame: self.frame, cell: (10, 20), update: &self.update, repo: Some("me/quill"), now: self.now };
            f(&mut self.panel, &mut ctx, &mut self.s)
        }
        fn items(&mut self) -> Vec<Item> {
            self.with(|p, c, _| p.run(c, None))
        }
        fn draw(&mut self) {
            let (w, h) = (self.frame.w, self.frame.h);
            let mut buf = std::mem::take(&mut self.buf);
            buf.fill(0x777777);
            self.with(|p, c, _| p.draw(c, &mut Canvas::new(&mut buf, w, h)));
            self.buf = buf;
        }
        /// Scrolls until something is fully on screen.
        fn find(&mut self, hot: Hot) -> Rect {
            self.panel.focus = Some(hot);
            self.panel.reveal = true;
            self.items();
            self.items();
            self.panel.focus = None;
            let items = self.items();
            let r = items.iter().rev().find(|i| i.hot == hot).unwrap_or_else(|| panic!("{hot:?} is missing")).rect;
            assert!(!r.empty(), "{hot:?} could not be scrolled to");
            r
        }
        fn click(&mut self, hot: Hot) -> Vec<Action> {
            let r = self.find(hot);
            // Somewhere in it that nothing else covers.
            let items = self.items();
            for y in (r.y..r.bottom()).step_by(2) {
                for x in (r.x..r.right()).step_by(3) {
                    if items.iter().rev().find(|i| i.rect.contains(x, y)).map(|i| i.hot) == Some(hot) {
                        return self.press(x, y);
                    }
                }
            }
            panic!("{hot:?} is completely covered");
        }
        fn press(&mut self, x: i32, y: i32) -> Vec<Action> {
            let a = self.with(|p, c, s| p.press(c, s, x, y));
            self.panel.release();
            a
        }
        fn key(&mut self, key: Key) -> Vec<Action> {
            self.with(|p, c, s| p.key(c, s, key))
        }
        fn write(&mut self, text: &str) {
            for c in text.chars() {
                self.key(Key::Char(c));
            }
        }
    }

    #[test]
    fn every_setting_is_in_the_menu_and_can_be_clicked() {
        for (w, h, scale) in [(1088, 605, 100), (600, 300, 100), (330, 260, 100), (320, 200, 200), (1900, 1000, 200)] {
            let mut b = Bench::new(w, h);
            for d in DEFS {
                b.s = Settings::default();
                b.s.set(Id::MenuScale, Value::Int(scale));
                b.panel.picker = None;
                b.panel.field = None;
                b.panel.drop = None;
                b.click(Hot::Tab(d.section));
                let before = b.s.value(d.id).clone();
                match d.kind {
                    _ if d.id == Id::Theme => drop(b.click(Hot::Theme(3))),
                    Kind::Toggle(_) => drop(b.click(Hot::Toggle(d.id))),
                    Kind::Slider(n, min, ..) => {
                        let r = b.find(Hot::Slider(d.id));
                        let x = if n > min { r.x + 8 } else { r.right() - 9 };
                        b.press(x, r.y + r.h / 2);
                    }
                    Kind::Choice(n, _) => drop(b.click(Hot::Option(d.id, if n == 0 { 1 } else { 0 }))),
                    Kind::Color(_) => {
                        if d.needs.is_some_and(|n| !b.s.on(n)) {
                            continue;
                        }
                        b.click(Hot::Swatch(d.id));
                        assert_eq!(b.panel.picker, Some(d.id));
                        b.click(Hot::Hue(d.id));
                        b.click(Hot::Shade(d.id, 0x808080));
                    }
                    Kind::Text(..) => {
                        b.click(Hot::Text(d.id));
                        b.write("abc");
                        b.key(Key::Enter);
                    }
                    Kind::Font(_) => {
                        b.click(Hot::Drop(d.id));
                        b.click(Hot::DropItem(2));
                    }
                }
                assert_ne!(*b.s.value(d.id), before, "{} did not change at {w}x{h}", d.key);
                b.draw();
                // And the arrow beside it puts it back.
                if d.id != Id::Theme && !THEME_IDS.contains(&d.id) {
                    b.click(Hot::Reset(d.id));
                    let before = if d.id == Id::MenuScale { default_value(d.id) } else { before };
                    assert_eq!(*b.s.value(d.id), before, "{} did not reset", d.key);
                }
            }
        }
    }

    #[test]
    fn disabled_settings_ignore_clicks() {
        let mut b = Bench::new(1088, 605);
        b.s.set(Id::Trail, Value::Bool(false));
        b.click(Hot::Tab(Section::Trail));
        let before = b.s.clone();
        b.click(Hot::Slider(Id::TrailLength));
        b.click(Hot::Option(Id::TrailStyle, 2));
        b.click(Hot::Toggle(Id::TrailMatch));
        b.click(Hot::Swatch(Id::TrailColor));
        for d in DEFS {
            assert_eq!(before.value(d.id), b.s.value(d.id));
        }
    }

    #[test]
    fn sliders_reach_both_ends_and_never_leave_their_range() {
        let mut b = Bench::new(1088, 605);
        for d in DEFS {
            let Kind::Slider(_, min, max, step, _) = d.kind else { continue };
            b.click(Hot::Tab(d.section));
            // The menu's own size changes the layout under the pointer, so it is checked last.
            if d.id == Id::MenuScale {
                continue;
            }
            let mut seen = vec![];
            let r = b.find(Hot::Slider(d.id));
            for x in (r.x..r.right()).chain([r.right() - 1]) {
                b.press(x, r.y + r.h / 2);
                let v = b.s.int(d.id);
                assert!((min..=max).contains(&v) && (v - min) % step == 0, "{} = {v}", d.key);
                seen.push(v);
            }
            assert_eq!((seen[0], *seen.last().unwrap()), (min, max), "{}", d.key);
            assert!(seen.windows(2).all(|w| w[0] <= w[1]), "{} went backwards", d.key);
        }
    }

    #[test]
    fn dragging_carries_on_outside_the_slider() {
        let mut b = Bench::new(1088, 605);
        b.click(Hot::Tab(Section::Text));
        let r = b.find(Hot::Slider(Id::FontSize));
        b.with(|p, c, s| p.press(c, s, r.x + 20, r.y + 5));
        b.with(|p, _, s| p.drag(s, 99999, -500));
        assert_eq!(b.s.int(Id::FontSize), 48);
        b.with(|p, _, s| p.drag(s, -99999, 900));
        assert_eq!(b.s.int(Id::FontSize), 6);
        b.panel.release();
        assert!(b.with(|p, _, s| p.drag(s, 99999, 0)).is_empty());
    }

    #[test]
    fn typing_a_number() {
        let mut b = Bench::new(1088, 605);
        b.click(Hot::Tab(Section::Text));
        b.click(Hot::Number(Id::FontSize));
        b.write("17");
        b.key(Key::Enter);
        assert_eq!(b.s.int(Id::FontSize), 17);
        b.click(Hot::Number(Id::FontSize));
        b.write("9999");
        b.click(Hot::Tab(Section::Text));
        assert_eq!(b.s.int(Id::FontSize), 48, "clicking away applies it, within limits");
        b.click(Hot::Number(Id::FontSize));
        b.write("oops");
        b.key(Key::Enter);
        assert_eq!(b.s.int(Id::FontSize), 48, "nonsense is ignored");
        b.click(Hot::Number(Id::FontSize));
        b.write("20");
        b.key(Key::Escape);
        assert_eq!(b.s.int(Id::FontSize), 48, "escape cancels");
    }

    #[test]
    fn typing_a_color() {
        let mut b = Bench::new(1088, 605);
        b.click(Hot::Swatch(Id::Background));
        b.click(Hot::Hex(Id::Background));
        b.write("#12ab9");
        assert_eq!(b.s.color(Id::Background), 0x000000);
        b.write("f");
        assert_eq!(b.s.color(Id::Background), 0x12ab9f, "applies as soon as it is complete");
        assert_eq!(b.s.int(Id::Theme), CUSTOM_THEME);
    }

    #[test]
    fn searching() {
        let mut b = Bench::new(1088, 605);
        b.write("glide time");
        let items = b.items();
        assert!(items.iter().any(|i| i.hot == Hot::Slider(Id::GlideSpeed)));
        assert!(!items.iter().any(|i| i.hot == Hot::Slider(Id::FontSize)));
        b.draw();
        b.write(" zzzz");
        assert_eq!(b.panel.rows(), [Row::Nothing]);
        b.key(Key::Escape);
        assert!(b.panel.query.is_empty() && b.panel.open, "first escape only clears the search");
        assert_eq!(b.key(Key::Escape), [Action::Close]);
    }

    #[test]
    fn everyday_words_find_things() {
        let mut b = Bench::new(1088, 605);
        for (word, wanted) in [
            ("dark", Row::Themes), ("light", Row::Themes), ("colour", Row::Themes), ("amber", Row::Themes),
            ("blink", Row::Set(Id::Blink)), ("zoom", Row::Set(Id::FontSize)), ("transparent", Row::Set(Id::Opacity)),
            ("see through", Row::Set(Id::Opacity)), ("history", Row::Set(Id::Scrollback)), ("sound", Row::Set(Id::Bell)),
            ("flash", Row::Set(Id::Bell)), ("mouse", Row::Set(Id::ScrollSpeed)), ("speed", Row::Set(Id::GlideSpeed)),
            ("animation", Row::Set(Id::Splash)), ("motion", Row::Set(Id::Glide)), ("motion", Row::Set(Id::Trail)),
            ("motion", Row::Set(Id::Blink)), ("motion", Row::Set(Id::Splash)), ("update", Row::Set(Id::AutoCheck)),
            ("update", Row::Update), ("reset", Row::Press(Button::ResetAll, "Reset every setting", "Reset")),
            ("copy", Row::Info("Ctrl+Shift+C", "Copy")), ("link", Row::Info("Ctrl+click", "Open a link")),
            ("shortcut", Row::Info("F11", "Full screen")), ("beam", Row::Set(Id::CursorShape)),
        ] {
            b.panel.query = word.into();
            assert!(b.panel.rows().contains(&wanted), "{word}");
            b.draw();
        }
    }

    #[test]
    fn the_custom_theme_has_a_card() {
        let mut b = Bench::new(1088, 605);
        let shown = |b: &mut Bench| b.items().iter().any(|i| i.hot == Hot::Theme(CUSTOM_THEME as usize));
        assert!(!shown(&mut b), "not until there is one");
        b.s.set(Id::Background, Value::Color(0x203040));
        assert!(shown(&mut b));
        b.click(Hot::Theme(1));
        b.draw();
        b.click(Hot::Theme(CUSTOM_THEME as usize));
        assert_eq!(b.s.color(Id::Background), 0x203040);
    }

    #[test]
    fn a_missing_font_is_mentioned() {
        let mut b = Bench::new(1088, 605);
        b.click(Hot::Tab(Section::Text));
        let y = |b: &mut Bench| b.find(Hot::Slider(Id::FontSize)).y;
        let before = y(&mut b);
        b.panel.set_missing_font(Some("Gone".into()));
        assert_eq!(y(&mut b), before, "another font is chosen");
        b.s.set(Id::Font, Value::Str("Gone".into()));
        assert!(y(&mut b) > before);
        b.draw();
    }

    #[test]
    fn greyed_out_settings_say_why() {
        let mut b = Bench::new(1088, 605);
        b.click(Hot::Tab(Section::Opening));
        let height = |b: &mut Bench| { b.items(); b.panel.content };
        let before = height(&mut b);
        b.s.set(Id::Splash, Value::Bool(false));
        assert!(height(&mut b) > before);
        b.draw();
    }

    #[test]
    fn every_setting_can_be_found_by_its_name() {
        let mut b = Bench::new(1088, 605);
        for d in DEFS {
            b.panel.query = d.label.to_string();
            let wanted = if d.id == Id::Theme { Row::Themes } else { Row::Set(d.id) };
            assert!(b.panel.rows().contains(&wanted), "{}", d.label);
        }
    }

    #[test]
    fn keyboard_reaches_everything() {
        let mut b = Bench::new(1088, 605);
        for section in Section::ALL {
            b.click(Hot::Tab(section));
            let all: Vec<Hot> = b.items().iter().map(|i| i.hot).collect();
            let mut seen = vec![];
            for _ in 0..all.len() + 2 {
                b.key(Key::Tab);
                let focus = b.panel.focus.unwrap();
                b.draw();
                let items = b.items();
                assert!(items.iter().any(|i| i.hot == focus && !i.rect.empty()), "{focus:?} is off screen");
                seen.push(focus);
            }
            for d in DEFS.iter().filter(|d| d.section == section) {
                let reached = seen.iter().any(|h| match *h {
                    Hot::Toggle(id) | Hot::Slider(id) | Hot::Option(id, _) | Hot::Swatch(id) | Hot::Drop(id) | Hot::Text(id) => id == d.id,
                    Hot::Theme(_) => d.id == Id::Theme,
                    _ => false,
                });
                assert!(reached, "Tab never reaches {}", d.key);
            }
        }
    }

    #[test]
    fn keyboard_changes_things() {
        let mut b = Bench::new(1088, 605);
        b.panel.focus = Some(Hot::Slider(Id::FontSize));
        b.key(Key::Right);
        assert_eq!(b.s.int(Id::FontSize), 13);
        b.panel.focus = Some(Hot::Toggle(Id::Glide));
        b.key(Key::Char(' '));
        assert!(!b.s.on(Id::Glide));
        b.panel.focus = Some(Hot::Option(Id::CursorShape, 0));
        b.key(Key::Right);
        assert_eq!(b.s.int(Id::CursorShape), 1);
        b.panel.focus = Some(Hot::Drop(Id::Font));
        b.key(Key::Enter);
        b.key(Key::Down);
        b.key(Key::Enter);
        assert_eq!(b.s.text(Id::Font), "Font 0");
    }

    #[test]
    fn reset_all_asks_first() {
        let mut b = Bench::new(1088, 605);
        b.s.set(Id::FontSize, Value::Int(30));
        b.s.set(Id::Theme, Value::Int(2));
        b.click(Hot::Tab(Section::About));
        assert!(b.click(Hot::Press(Button::ResetAll)).is_empty());
        assert_eq!(b.s.int(Id::FontSize), 30);
        b.click(Hot::Press(Button::ResetAll));
        for d in DEFS {
            assert_eq!(*b.s.value(d.id), default_value(d.id), "{}", d.key);
        }
    }

    #[test]
    fn closing_keeps_what_was_typed() {
        let mut b = Bench::new(1088, 605);
        b.click(Hot::Tab(Section::Terminal));
        b.click(Hot::Text(Id::StartDir));
        b.write("~/code");
        let actions = b.panel.close(&mut b.s);
        assert_eq!(actions, [Action::Changed(vec![Id::StartDir])]);
        assert_eq!(b.s.text(Id::StartDir), "~/code");
    }

    #[test]
    fn stays_inside_the_window_at_any_size() {
        for (w, h) in [(1, 1), (5, 5), (60, 40), (200, 900), (320, 220), (2000, 300)] {
            for scale in [75, 100, 200] {
                let mut b = Bench::new(w, h);
                b.s.set(Id::MenuScale, Value::Int(scale));
                for section in Section::ALL {
                    b.panel.section = section;
                    b.panel.picker = Some(Id::Background);
                    b.draw();
                    let inside = b.frame.inside();
                    for (i, p) in b.buf.iter().enumerate() {
                        assert!(inside.contains((i % w) as i32, (i / w) as i32) || *p == 0x777777);
                    }
                }
            }
        }
    }

    #[test]
    fn pasting_into_the_search() {
        let mut b = Bench::new(1088, 605);
        b.with(|p, _, s| p.paste(s, "glide\nnow\u{1b}"));
        assert_eq!(b.panel.query, "glidenow");
    }

    #[test]
    fn hsv_round_trips() {
        for c in [0, 0xffffff, 0x0a0a0a, 0xff0000, 0x00ff00, 0x0000ff, 0x123456, 0xd7555f, 0x7f7f80, 0xfe01fd] {
            assert_eq!(from_hsv(to_hsv(c)), c, "{c:06x}");
        }
    }

    #[test]
    fn only_animates_when_something_moves() {
        let mut b = Bench::new(600, 680);
        b.draw();
        assert!(!b.panel.animating(), "a still settings window must let Quill sleep");
        b.click(Hot::Tab(Section::Trail));
        b.draw();
        assert!(b.panel.animating());
        b.click(Hot::Tab(Section::Text));
        b.draw();
        assert!(!b.panel.animating());
    }

    #[test]
    fn empty_space_drags_the_window() {
        let mut b = Bench::new(600, 680);
        assert_eq!(b.press(40, 600), [Action::Move]);
        assert_eq!(b.press(8, 8), [Action::Move]);
    }

    #[test]
    fn updates_page_in_every_state() {
        for (w, h) in [(600, 680), (340, 280)] {
            let mut b = Bench::new(w, h);
            b.click(Hot::Tab(Section::About));
            let v = || "9.9.9".to_string();
            for (status, button) in [
                (Status::Idle, Some(Button::CheckUpdates)),
                (Status::Checking, None),
                (Status::UpToDate, Some(Button::CheckUpdates)),
                (Status::Available(v()), Some(Button::InstallUpdate)),
                (Status::Installing(v()), None),
                (Status::Installed(v()), None),
                (Status::Failed("something rather long that has to wrap onto more than one line".into()), Some(Button::CheckUpdates)),
            ] {
                b.update = status;
                b.draw();
                for which in [Button::CheckUpdates, Button::InstallUpdate] {
                    let shown = b.items().iter().any(|i| i.hot == Hot::Press(which));
                    assert_eq!(shown, button == Some(which), "{:?}", b.update);
                }
                if let Some(button) = button {
                    assert_eq!(b.click(Hot::Press(button)), [Action::Press(button)]);
                }
            }
        }
    }
}
