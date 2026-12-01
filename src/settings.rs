//! Every setting Quill has. The menu, the config file and the app all read this one list.

use std::path::{Path, PathBuf};
use std::{env, fs, io};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Look,
    Text,
    Cursor,
    Trail,
    Opening,
    Window,
    Terminal,
    About,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Look,
        Section::Text,
        Section::Cursor,
        Section::Trail,
        Section::Opening,
        Section::Window,
        Section::Terminal,
        Section::About,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Section::Look => "Colors",
            Section::Text => "Text",
            Section::Cursor => "Cursor",
            Section::Trail => "Trail",
            Section::Opening => "Opening",
            Section::Window => "Window",
            Section::Terminal => "Terminal",
            Section::About => "About",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Toggle(bool),
    /// default, min, max, step, unit
    Slider(i32, i32, i32, i32, &'static str),
    Choice(usize, &'static [&'static str]),
    Color(u32),
    /// default, hint shown while empty
    Text(&'static str, &'static str),
    Font(&'static str),
}

pub struct Def {
    pub id: Id,
    pub key: &'static str,
    pub section: Section,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    /// Greyed out in the menu while this toggle is off.
    pub needs: Option<Id>,
}

/// Settings that older versions had. Config files may still mention them.
const REMOVED: [&str; 15] = [
    "menu_animation", "bold_is_bright", "letter_spacing", "sharp_text", "bold", "italic",
    "cursor_flash_speed", "cursor_solid_while_typing", "programs_set_cursor", "start_width", "start_height",
    "always_on_top", "programs_get_right_click", "repository", "opening_name",
];

macro_rules! settings {
    ($($id:ident $key:literal $section:ident $label:literal $help:literal $kind:expr $(; $needs:ident)?)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[repr(usize)]
        pub enum Id { $($id),* }

        pub static DEFS: &[Def] = {
            use Kind::*;
            &[$(Def {
                id: Id::$id, key: $key, section: Section::$section, label: $label, help: $help, kind: $kind,
                needs: settings!(@needs $($needs)?),
            }),*]
        };
    };
    (@needs) => { None };
    (@needs $needs:ident) => { Some(Id::$needs) };
}

settings! {
    Theme "theme" Look "Theme" "Sets every color below at once." Choice(0, &["Mono", "Paper", "Ink", "Midnight", "Phosphor", "Amber", "Blush", "Custom"])
    Background "background" Look "Background" "" Color(0x000000)
    Foreground "foreground" Look "Text" "" Color(0xffffff)
    Selection "selection" Look "Selection" "Behind text you highlight." Color(0x444444)
    Border "border_color" Look "Border" "The line around the window." Color(0xffffff)
    Saturation "program_colors" Look "Program colors" "How colorful programs may be. 0% is pure black and white." Slider(100, 0, 100, 5, "%")
    Ansi0 "black" Look "Black" "" Color(0x1a1a1a)
    Ansi1 "red" Look "Red" "" Color(0xb4b4b4)
    Ansi2 "green" Look "Green" "" Color(0xd2d2d2)
    Ansi3 "yellow" Look "Yellow" "" Color(0xe6e6e6)
    Ansi4 "blue" Look "Blue" "" Color(0x969696)
    Ansi5 "magenta" Look "Magenta" "" Color(0xaaaaaa)
    Ansi6 "cyan" Look "Cyan" "" Color(0xc8c8c8)
    Ansi7 "white" Look "White" "" Color(0xdcdcdc)
    Ansi8 "bright_black" Look "Bright black" "" Color(0x5a5a5a)
    Ansi9 "bright_red" Look "Bright red" "" Color(0xc8c8c8)
    Ansi10 "bright_green" Look "Bright green" "" Color(0xe6e6e6)
    Ansi11 "bright_yellow" Look "Bright yellow" "" Color(0xf5f5f5)
    Ansi12 "bright_blue" Look "Bright blue" "" Color(0xafafaf)
    Ansi13 "bright_magenta" Look "Bright magenta" "" Color(0xbebebe)
    Ansi14 "bright_cyan" Look "Bright cyan" "" Color(0xdcdcdc)
    Ansi15 "bright_white" Look "Bright white" "" Color(0xffffff)

    Font "font" Text "Font" "Monospace fonts installed on this computer." Font("FreeMono")
    FontSize "font_size" Text "Size" "Ctrl + and Ctrl - also work." Slider(12, 6, 48, 1, " pt")
    LineHeight "line_height" Text "Line height" "" Slider(100, 80, 200, 5, "%")
    FontWeight "thickness" Text "Thickness" "Makes thin fonts heavier." Slider(0, 0, 10, 1, "")

    CursorShape "cursor_shape" Cursor "Shape" "" Choice(0, &["Beam", "Block", "Underline"])
    CursorSize "cursor_thickness" Cursor "Thickness" "For the beam and underline shapes." Slider(1, 1, 8, 1, " px")
    CursorColor "cursor_color" Cursor "Color" "" Color(0xffffff)
    Blink "cursor_flash" Cursor "Flash" "" Choice(2, &["Off", "Flash", "Pulse"])
    Glide "cursor_glide" Cursor "Glide" "Slide to the next letter instead of jumping." Toggle(true)
    GlideSpeed "cursor_glide_time" Cursor "Glide time" "Lower is snappier." Slider(180, 20, 400, 10, " ms") ; Glide
    Hollow "cursor_hollow" Cursor "Outline when unfocused" "" Toggle(false)

    Trail "trail" Trail "Ninja trail" "A slash that follows the cursor." Toggle(true)
    TrailStyle "trail_style" Trail "Style" "" Choice(0, &["Blade", "Ribbon", "Ghosts"]) ; Trail
    TrailWhen "trail_when" Trail "Show it" "" Choice(0, &["While typing", "Always"]) ; Trail
    TrailLength "trail_length" Trail "Length" "How long the trail hangs around." Slider(260, 60, 1200, 20, " ms") ; Trail
    TrailWidth "trail_width" Trail "Width" "Compared to the cursor." Slider(75, 10, 200, 5, "%") ; Trail
    TrailOpacity "trail_opacity" Trail "Brightness" "" Slider(60, 5, 100, 5, "%") ; Trail
    TrailGlow "trail_glow" Trail "Glow" "" Slider(35, 0, 100, 5, "%") ; Trail
    Sparks "trail_sparks" Trail "Sparks" "Little specks thrown off as you type." Slider(1, 0, 12, 1, "") ; Trail
    TrailMatch "trail_matches_cursor" Trail "Same color as cursor" "" Toggle(true) ; Trail
    TrailColor "trail_color" Trail "Trail color" "Used when the switch above is off." Color(0xffffff) ; Trail

    Splash "opening" Opening "Opening animation" "Press any key to skip it." Toggle(true)
    SplashStyle "opening_style" Opening "Style" "" Choice(0, &["Quill", "Slice", "Fade"]) ; Splash
    SplashTime "opening_time" Opening "Length" "" Slider(1000, 400, 4000, 100, " ms") ; Splash
    SplashSize "opening_logo_size" Opening "Feather size" "" Slider(40, 40, 200, 10, "%") ; Splash

    Padding "padding" Window "Padding" "Space around the text." Slider(28, 0, 120, 2, " px")
    BorderWidth "border_width" Window "Border" "" Slider(1, 0, 12, 1, " px")
    Opacity "opacity" Window "Opacity" "Needs a desktop with compositing." Slider(100, 30, 100, 5, "%")
    Remember "remember_window" Window "Remember size and place" "Open where you last closed it." Toggle(true)
    TitleBar "title_bar" Window "Title bar" "Your desktop's own title bar." Toggle(false)
    MenuScale "menu_size" Window "Menu size" "How big this window's contents are." Slider(100, 75, 200, 5, "%")
    Fps "frame_rate" Window "Frame rate" "Higher is smoother and uses more power." Choice(1, &["30", "60", "120", "144"])

    Prompt "prompt" Terminal "Prompt" "Works in fish and bash. Applies to new windows." Choice(0, &["Cursor only", "My shell's"])
    Greeting "greeting" Terminal "Shell greeting" "fish's welcome message. Applies to new windows." Toggle(true)
    Shell "shell" Terminal "Shell" "Applies to new windows." Text("", "Your login shell")
    StartDir "start_folder" Terminal "Start folder" "Applies to new windows." Text("", "Your home folder")
    Scrollback "scrollback" Terminal "Scrollback" "Lines of history to keep." Slider(10000, 0, 100000, 1000, "")
    ScrollSpeed "scroll_speed" Terminal "Scroll speed" "Lines per wheel notch." Slider(3, 1, 20, 1, "")
    CopyOnSelect "copy_on_select" Terminal "Copy on select" "Also put highlighted text on the main clipboard." Toggle(false)
    MiddlePaste "middle_click_paste" Terminal "Middle-click paste" "" Toggle(true)
    Bell "bell" Terminal "Bell" "" Choice(1, &["Off", "Flash border"])

    AutoCheck "check_for_updates" About "Check for updates" "Once a day, asks GitHub for the newest version number. Nothing is installed until you say so." Toggle(true)
}

/// The colors a theme sets, in the same order as `Theme::colors`.
pub const THEME_IDS: [Id; 22] = [
    Id::Background, Id::Foreground, Id::Selection, Id::Border, Id::CursorColor, Id::TrailColor,
    Id::Ansi0, Id::Ansi1, Id::Ansi2, Id::Ansi3, Id::Ansi4, Id::Ansi5, Id::Ansi6, Id::Ansi7,
    Id::Ansi8, Id::Ansi9, Id::Ansi10, Id::Ansi11, Id::Ansi12, Id::Ansi13, Id::Ansi14, Id::Ansi15,
];

/// Background, text, selection, border, cursor, trail, then the sixteen ANSI colors.
pub const THEMES: [[u32; 22]; 7] = [
    // Mono
    [0x000000, 0xffffff, 0x444444, 0xffffff, 0xffffff, 0xffffff,
     0x1a1a1a, 0xb4b4b4, 0xd2d2d2, 0xe6e6e6, 0x969696, 0xaaaaaa, 0xc8c8c8, 0xdcdcdc,
     0x5a5a5a, 0xc8c8c8, 0xe6e6e6, 0xf5f5f5, 0xafafaf, 0xbebebe, 0xdcdcdc, 0xffffff],
    // Paper
    [0xffffff, 0x111111, 0xd6d6d6, 0x111111, 0x000000, 0x000000,
     0x111111, 0xb3261e, 0x2f7d32, 0x8a6100, 0x1f5fae, 0x8a3b91, 0x0f7474, 0x6b6b6b,
     0x4a4a4a, 0xd1433a, 0x3f9a43, 0xa87800, 0x3579cc, 0xa553ad, 0x1c9090, 0x8c8c8c],
    // Ink
    [0x0a0a0a, 0xf2f2f2, 0x3d3d3d, 0xf2f2f2, 0xffffff, 0xffffff,
     0x1c1c1c, 0xd7555f, 0x8fbf8f, 0xd9b877, 0x7f9fc9, 0xb98fbf, 0x84bdbd, 0xd0d0d0,
     0x5a5a5a, 0xf07f87, 0xb0dcb0, 0xf0d59b, 0xa6c3ea, 0xd6b0dc, 0xa9dede, 0xffffff],
    // Midnight
    [0x0b1020, 0xdfe6f5, 0x26345c, 0x8fa7e0, 0xc9d7ff, 0x9db8ff,
     0x1a2238, 0xe06c75, 0x8cc99a, 0xe0c07c, 0x7aa2f7, 0xb49be8, 0x7cc4d8, 0xc9d1e5,
     0x4b587c, 0xf08d95, 0xa9dfb5, 0xf0d69b, 0x9dbcff, 0xccb8f5, 0x9edceb, 0xffffff],
    // Phosphor
    [0x050a06, 0x8df5a5, 0x17401f, 0x4fd06c, 0xb6ffc6, 0x6dff8e,
     0x0e1a10, 0x5fbf75, 0x8df5a5, 0xb8f58d, 0x5fd0a0, 0x7fe0b0, 0x8df5d5, 0xb6ffc6,
     0x2f6b3d, 0x7fe095, 0xb6ffc6, 0xd5ffb0, 0x8df0c5, 0xa5f5cb, 0xb6ffe5, 0xe5ffec],
    // Amber
    [0x0c0803, 0xffc46b, 0x4a310e, 0xe69a2e, 0xffd899, 0xffb547,
     0x1f1608, 0xe07b39, 0xd9a441, 0xffc46b, 0xc98f3c, 0xe0924f, 0xe6b566, 0xffd899,
     0x6b4a1c, 0xff9a57, 0xf0c060, 0xffd899, 0xe6ad5c, 0xf5ad70, 0xffcf8a, 0xfff0d6],
    // Blush
    [0x0a0909, 0xe2dfdd, 0x4a1015, 0xd9a5a9, 0xd9a5a9, 0xd9a5a9,
     0x1c1919, 0xc8323e, 0x8fbf9a, 0xd9b38c, 0x8aa4c8, 0xd9a5a9, 0x9cc3c3, 0xcfcac8,
     0x4a4444, 0xe8737c, 0xb5dcbf, 0xecd0ae, 0xb2c6e2, 0xecc6c9, 0xc2e0e0, 0xf7f4f2],
];
pub const CUSTOM_THEME: i32 = THEMES.len() as i32;

#[derive(Clone, PartialEq, Debug)]
pub enum Value {
    Bool(bool),
    Int(i32),
    Color(u32),
    Str(String),
}

#[derive(Clone)]
pub struct Settings {
    values: Vec<Value>,
    /// The last colors that were not a theme's, kept while a theme is chosen.
    custom: Option<[u32; 22]>,
    /// How many pixels the screen wants for each one asked for. Never saved, and always 1 on X11.
    pub scale: f32,
}

pub fn def(id: Id) -> &'static Def {
    &DEFS[id as usize]
}

/// Settings that a window already open does not pick up.
pub fn for_new_windows(id: Id) -> bool {
    matches!(id, Id::Prompt | Id::Greeting | Id::Shell | Id::StartDir)
}

/// Other words people look for a setting by.
pub fn keywords(id: Id) -> &'static str {
    match id {
        Id::Theme => "dark light color colour scheme mode look appearance",
        Id::Background | Id::Foreground | Id::Selection | Id::Border | Id::CursorColor | Id::TrailColor => "colour",
        Id::Saturation => "colour saturation grey gray monochrome black white",
        Id::Font => "typeface family",
        Id::FontSize => "zoom bigger smaller large text scale",
        Id::LineHeight => "spacing",
        Id::FontWeight => "bold heavy weight",
        Id::CursorShape => "caret bar line style",
        Id::CursorSize => "caret width",
        Id::Blink => "blink blinking caret motion animation",
        Id::Glide => "smooth motion animation move",
        Id::GlideSpeed => "speed smooth motion animation",
        Id::Hollow => "inactive focus",
        Id::Trail => "motion animation effect slash",
        Id::TrailLength => "duration speed",
        Id::TrailOpacity => "opacity alpha",
        Id::Sparks => "particles motion animation",
        Id::Splash => "startup intro start motion animation feather logo",
        Id::SplashStyle => "animation intro",
        Id::SplashTime => "speed duration",
        Id::Padding => "margin spacing gap",
        Id::BorderWidth => "outline frame edge thickness",
        Id::Opacity => "transparent transparency see through translucent alpha",
        Id::Remember => "position",
        Id::TitleBar => "decorations frame buttons",
        Id::MenuScale => "zoom bigger settings scale",
        Id::Fps => "fps performance speed smooth battery motion",
        Id::Prompt => "ps1 path",
        Id::Greeting => "welcome message",
        Id::Shell => "bash fish zsh program",
        Id::StartDir => "directory path working home",
        Id::Scrollback => "history lines buffer",
        Id::ScrollSpeed => "mouse wheel",
        Id::CopyOnSelect => "clipboard mouse",
        Id::MiddlePaste => "mouse clipboard",
        Id::Bell => "sound beep alert notification flash",
        Id::AutoCheck => "upgrade version new internet network privacy",
        _ => "",
    }
}

pub fn default_value(id: Id) -> Value {
    match def(id).kind {
        Kind::Toggle(b) => Value::Bool(b),
        Kind::Slider(n, ..) => Value::Int(n),
        Kind::Choice(n, _) => Value::Int(n as i32),
        Kind::Color(c) => Value::Color(c),
        Kind::Text(s, _) | Kind::Font(s) => Value::Str(s.into()),
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings { values: DEFS.iter().map(|d| default_value(d.id)).collect(), custom: None, scale: 1.0 }
    }
}

impl Settings {
    pub fn value(&self, id: Id) -> &Value {
        &self.values[id as usize]
    }
    pub fn on(&self, id: Id) -> bool {
        matches!(self.value(id), Value::Bool(true))
    }
    pub fn int(&self, id: Id) -> i32 {
        if let Value::Int(n) = self.value(id) { *n } else { 0 }
    }
    pub fn color(&self, id: Id) -> u32 {
        if let Value::Color(c) = self.value(id) { *c } else { 0 }
    }
    pub fn text(&self, id: Id) -> &str {
        if let Value::Str(s) = self.value(id) { s } else { "" }
    }
    /// A percentage as a fraction.
    pub fn frac(&self, id: Id) -> f32 {
        self.int(id) as f32 / 100.0
    }
    /// A size in pixels, as many as the screen needs. Something is never scaled to nothing.
    pub fn px(&self, id: Id) -> i32 {
        let n = self.int(id);
        self.scaled(n).max(n.min(1))
    }
    pub fn scaled(&self, n: i32) -> i32 {
        (n as f32 * self.scale).round() as i32
    }
    pub fn ansi(&self, i: usize) -> u32 {
        self.color(THEME_IDS[6 + i])
    }
    pub fn enabled(&self, id: Id) -> bool {
        def(id).needs.is_none_or(|n| self.on(n))
    }
    pub fn trail_color(&self) -> u32 {
        self.color(if self.on(Id::TrailMatch) { Id::CursorColor } else { Id::TrailColor })
    }
    pub fn fps(&self) -> u32 {
        [30, 60, 120, 144][self.int(Id::Fps) as usize]
    }

    /// Set one value, clamped to what the setting allows. Returns every setting that changed.
    pub fn set(&mut self, id: Id, value: Value) -> Vec<Id> {
        let value = match (def(id).kind, value) {
            (Kind::Toggle(_), v @ Value::Bool(_)) => v,
            (Kind::Slider(_, min, max, ..), Value::Int(n)) => Value::Int(n.clamp(min, max)),
            (Kind::Choice(_, o), Value::Int(n)) => Value::Int(n.clamp(0, o.len() as i32 - 1)),
            (Kind::Color(_), Value::Color(c)) => Value::Color(c & 0xffffff),
            (Kind::Text(..) | Kind::Font(_), Value::Str(s)) => Value::Str(s),
            _ => return vec![],
        };
        let mut changed = vec![];
        if id == Id::Theme && self.int(Id::Theme) == CUSTOM_THEME && value != Value::Int(CUSTOM_THEME) {
            self.custom = Some(THEME_IDS.map(|id| self.color(id)));
        }
        self.put(id, value, &mut changed);
        if id == Id::Theme {
            let colors = THEMES.get(self.int(Id::Theme) as usize).copied().or(self.custom);
            if let Some(colors) = &colors {
                for (id, color) in THEME_IDS.into_iter().zip(colors) {
                    self.put(id, Value::Color(*color), &mut changed);
                }
            }
        } else if THEME_IDS.contains(&id) && !changed.is_empty() {
            let theme = self.matching_theme();
            self.put(Id::Theme, Value::Int(theme), &mut changed);
        }
        changed
    }

    fn put(&mut self, id: Id, value: Value, changed: &mut Vec<Id>) {
        if self.values[id as usize] != value {
            self.values[id as usize] = value;
            changed.push(id);
        }
    }

    /// The colors to show for the Custom theme, if there are any.
    pub fn custom(&self) -> Option<[u32; 22]> {
        if self.int(Id::Theme) == CUSTOM_THEME { Some(THEME_IDS.map(|id| self.color(id))) } else { self.custom }
    }

    fn matching_theme(&self) -> i32 {
        let same = |t: &[u32; 22]| THEME_IDS.iter().zip(t).all(|(id, c)| self.color(*id) == *c);
        THEMES.iter().position(same).map_or(CUSTOM_THEME, |i| i as i32)
    }

    pub fn reset(&mut self, id: Id) -> Vec<Id> {
        self.set(id, self.base_value(id))
    }

    /// What "reset" goes back to. Colors go back to the chosen theme's.
    pub fn base_value(&self, id: Id) -> Value {
        let theme = THEMES.get(self.int(Id::Theme) as usize);
        match (THEME_IDS.iter().position(|t| *t == id), theme) {
            (Some(i), Some(theme)) => Value::Color(theme[i]),
            _ => default_value(id),
        }
    }

    pub fn modified(&self, id: Id) -> bool {
        *self.value(id) != self.base_value(id)
    }

    // ---- the config file ----

    /// Reads a config. Anything unreadable keeps its default and is reported.
    pub fn parse(text: &str) -> (Settings, Vec<String>) {
        let mut s = Settings::default();
        let mut problems = vec![];
        let mut colors = vec![];
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
                continue;
            }
            let Some((key, raw)) = line.split_once('=') else {
                problems.push(format!("line {}: expected key = value", n + 1));
                continue;
            };
            let key = key.trim();
            if REMOVED.contains(&key) {
                continue;
            }
            if key == "custom_colors" {
                match parse_custom(raw.trim()) {
                    Some(c) => s.custom = Some(c),
                    None => problems.push(format!("line {}: bad value for \"{key}\"", n + 1)),
                }
                continue;
            }
            let Some(def) = DEFS.iter().find(|d| d.key == key) else {
                problems.push(format!("line {}: unknown setting \"{key}\"", n + 1));
                continue;
            };
            match parse_value(&def.kind, raw.trim()) {
                // Colors in the file adjust the theme, wherever the theme line is.
                Some(value) if THEME_IDS.contains(&def.id) => colors.push((def.id, value)),
                Some(value) => drop(s.set(def.id, value)),
                None => problems.push(format!("line {}: bad value for \"{key}\"", n + 1)),
            }
        }
        for (id, value) in colors {
            s.values[id as usize] = value;
        }
        s.values[Id::Theme as usize] = Value::Int(s.matching_theme());
        (s, problems)
    }

    pub fn write(&self) -> String {
        let mut out = String::from("# Quill settings. Right-click in Quill to change these with a menu.\n");
        for section in Section::ALL {
            let defs: Vec<_> = DEFS.iter().filter(|d| d.section == section).collect();
            if defs.is_empty() {
                continue;
            }
            out += &format!("\n[{}]\n", section.name().to_lowercase());
            for d in defs {
                // A theme says what its colors are, so they are only written for a custom one.
                if THEME_IDS.contains(&d.id) && self.int(Id::Theme) != CUSTOM_THEME {
                    continue;
                }
                if let Kind::Choice(_, options) = d.kind {
                    out += &format!("# {}\n", options.join(", "));
                }
                let value = match (self.value(d.id), d.kind) {
                    (Value::Bool(b), _) => b.to_string(),
                    (Value::Int(n), Kind::Choice(_, options)) => quote(options[*n as usize]),
                    (Value::Int(n), _) => n.to_string(),
                    (Value::Color(c), _) => quote(&format!("#{c:06x}")),
                    (Value::Str(s), _) => quote(s),
                };
                out += &format!("{} = {value}\n", d.key);
            }
            if section == Section::Look && self.int(Id::Theme) != CUSTOM_THEME {
                if let Some(c) = self.custom {
                    let list: Vec<String> = c.iter().map(|c| format!("#{c:06x}")).collect();
                    out += &format!("# What choosing Custom goes back to.\ncustom_colors = {}\n", quote(&list.join(" ")));
                }
            }
        }
        out
    }

    pub fn load(path: &Path) -> Settings {
        let Ok(text) = fs::read_to_string(path) else { return Settings::default() };
        let (settings, problems) = Settings::parse(&text);
        for p in problems {
            eprintln!("quill: {}: {p}", path.display());
        }
        settings
    }

    /// Saves only the settings changed here, so two open windows do not undo each other.
    pub fn save(&self, path: &Path, changed: &[Id]) -> io::Result<()> {
        // Never replace a file that exists but could not be read.
        let mut on_disk = match fs::read_to_string(path) {
            Ok(text) => Settings::parse(&text).0,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Settings::default(),
            Err(e) => return Err(e),
        };
        for id in changed {
            on_disk.values[*id as usize] = self.values[*id as usize].clone();
        }
        if changed.contains(&Id::Theme) {
            on_disk.custom = self.custom.or(on_disk.custom);
            // A theme is all of its colors, not just those that this window saw change.
            for id in THEME_IDS {
                on_disk.values[id as usize] = self.values[id as usize].clone();
            }
        }
        on_disk.values[Id::Theme as usize] = Value::Int(on_disk.matching_theme());
        // Follow a symlink, so a config kept in a dotfiles folder stays a link.
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir)?;
        }
        let temp = target.with_extension(format!("tmp{}", std::process::id()));
        fs::write(&temp, on_disk.write())?;
        fs::rename(&temp, &target).inspect_err(|_| {
            let _ = fs::remove_file(&temp);
        })
    }
}

/// The 22 colors of a theme, in `THEME_IDS` order.
fn parse_custom(raw: &str) -> Option<[u32; 22]> {
    let Value::Str(text) = parse_value(&Kind::Text("", ""), raw)? else { return None };
    let colors: Option<Vec<u32>> = text.split_whitespace().map(parse_color).collect();
    colors?.try_into().ok()
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            c => out.push(c),
        }
    }
    out + "\""
}

/// The quoted string at the start of `raw`, or everything up to a comment.
fn unquote(raw: &str) -> Option<String> {
    let Some(rest) = raw.strip_prefix('"') else {
        return Some(raw.split('#').next().unwrap_or("").trim().to_string());
    };
    let mut out = String::new();
    let mut chars = rest.chars();
    loop {
        match chars.next()? {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                c => out.push(c),
            },
            c => out.push(c),
        }
    }
}

fn parse_value(kind: &Kind, raw: &str) -> Option<Value> {
    let text = unquote(raw)?;
    Some(match *kind {
        Kind::Toggle(_) => Value::Bool(match text.as_str() {
            "true" => true,
            "false" => false,
            _ => return None,
        }),
        Kind::Slider(_, min, max, ..) => Value::Int(text.parse::<i32>().ok()?.clamp(min, max)),
        Kind::Choice(_, options) => Value::Int(options.iter().position(|o| o.eq_ignore_ascii_case(&text))? as i32),
        Kind::Color(_) => Value::Color(parse_color(&text)?),
        Kind::Text(..) | Kind::Font(_) => Value::Str(text),
    })
}

/// `#rrggbb` or `#rgb`, with or without the `#`.
pub fn parse_color(text: &str) -> Option<u32> {
    let hex = text.trim().trim_start_matches('#');
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok(),
        3 => {
            let n = u32::from_str_radix(hex, 16).ok()?;
            Some((n >> 8 & 15) * 0x110000 | (n >> 4 & 15) * 0x1100 | (n & 15) * 0x11)
        }
        _ => None,
    }
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").unwrap_or_else(|| "/".into())).join(fallback))
        .join("quill")
}

pub fn config_path() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("config.toml")
}

pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}

/// For things that are remembered rather than chosen.
pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_is_consistent() {
        for (i, d) in DEFS.iter().enumerate() {
            assert_eq!(d.id as usize, i);
            assert_eq!(DEFS.iter().filter(|o| o.key == d.key).count(), 1, "{}", d.key);
            if let Kind::Slider(n, min, max, step, _) = d.kind {
                assert!(min <= n && n <= max && step > 0, "{}", d.key);
                assert_eq!((n - min) % step, 0, "{} default is off its own steps", d.key);
            }
            if let Some(n) = d.needs {
                assert!(matches!(def(n).kind, Kind::Toggle(_)));
            }
        }
        let Kind::Choice(_, names) = def(Id::Theme).kind else { panic!() };
        assert_eq!(names.len(), THEMES.len() + 1);
        assert_eq!(Settings::default().matching_theme(), 0, "defaults must be the first theme");
    }

    #[test]
    fn round_trips() {
        let mut s = Settings::default();
        s.set(Id::Theme, Value::Int(4));
        s.set(Id::Shell, Value::Str("/bin/we\"ird \\ # shell".into()));
        s.set(Id::FontSize, Value::Int(21));
        s.set(Id::Trail, Value::Bool(false));
        let (t, problems) = Settings::parse(&s.write());
        assert!(problems.is_empty(), "{problems:?}");
        assert!(s.values == t.values);
    }

    #[test]
    fn bad_files_never_panic() {
        let (s, problems) = Settings::parse(
            "font_size = 9999\ntrail = maybe\nnonsense\nwat = 1\nbackground = \"#12\"\nfont = \"unclosed\nborder_color = #abc\ncursor_shape = block # ok\n",
        );
        assert_eq!(s.int(Id::FontSize), 48);
        assert!(s.on(Id::Trail));
        assert_eq!(s.int(Id::CursorShape), 1);
        assert_eq!(s.text(Id::Font), "FreeMono");
        // An unquoted #abc reads as a comment, so it is reported instead of guessed at.
        assert_eq!(problems.len(), 6, "{problems:?}");
    }

    #[test]
    fn configs_from_older_versions_still_load() {
        let old: String = REMOVED.iter().map(|key| format!("{key} = true\n")).collect();
        let (s, problems) = Settings::parse(&format!("{old}font_size = 20"));
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(s.int(Id::FontSize), 20);
        assert!(REMOVED.iter().all(|key| DEFS.iter().all(|d| d.key != *key)));
    }

    #[test]
    fn custom_colors_survive_trying_a_theme() {
        let mut s = Settings::default();
        assert_eq!(s.custom(), None);
        s.set(Id::Background, Value::Color(0x203040));
        s.set(Id::Ansi3, Value::Color(0x445566));
        s.set(Id::Theme, Value::Int(5));
        s.set(Id::Theme, Value::Int(1));
        assert_eq!(s.color(Id::Background), 0xffffff);
        let (t, problems) = Settings::parse(&s.write());
        assert!(problems.is_empty(), "{problems:?}");
        assert!(t.values == s.values && t.custom == s.custom);
        s = t;
        let changed = s.set(Id::Theme, Value::Int(CUSTOM_THEME));
        assert!(changed.contains(&Id::Background));
        assert_eq!((s.color(Id::Background), s.color(Id::Ansi3), s.int(Id::Theme)), (0x203040, 0x445566, CUSTOM_THEME));
        assert!(!s.write().contains("custom_colors"), "the colors themselves are written instead");
        let bad = Settings::parse("custom_colors = \"#123456\"\ncustom_colors = 4\nfont_size = 20");
        assert_eq!((bad.1.len(), bad.0.custom, bad.0.int(Id::FontSize)), (2, None, 20));
    }

    #[test]
    fn saving_keeps_custom_colors() {
        let dir = env::temp_dir().join(format!("quill-custom-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut a = Settings::default();
        let ids = a.set(Id::Background, Value::Color(0x203040));
        a.save(&path, &ids).unwrap();
        let ids = a.set(Id::Theme, Value::Int(1));
        a.save(&path, &ids).unwrap();
        // Another window that knows nothing of them saves something else.
        let mut b = Settings::default();
        let ids = b.set(Id::FontSize, Value::Int(20));
        b.save(&path, &ids).unwrap();
        let ids = b.set(Id::Theme, Value::Int(3));
        b.save(&path, &ids).unwrap();
        let mut c = Settings::load(&path);
        assert_eq!(c.int(Id::Theme), 3, "no mix of two themes");
        c.set(Id::Theme, Value::Int(CUSTOM_THEME));
        assert_eq!(c.color(Id::Background), 0x203040);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn themes_cascade_and_detect_edits() {
        let mut s = Settings::default();
        assert!(s.set(Id::Theme, Value::Int(1)).contains(&Id::Background));
        assert_eq!(s.color(Id::Background), 0xffffff);
        assert!(!s.modified(Id::Background));
        s.set(Id::Background, Value::Color(0x123456));
        assert_eq!(s.int(Id::Theme), CUSTOM_THEME);
        s.set(Id::Background, Value::Color(0xffffff));
        assert_eq!(s.int(Id::Theme), 1, "editing back to a theme selects it again");
    }

    #[test]
    fn editing_the_theme_by_hand_works() {
        let text = Settings::default().write().replace("theme = \"Mono\"", "theme = \"Paper\"");
        assert_eq!(Settings::parse(&text).0.color(Id::Background), 0xffffff);
        let (s, _) = Settings::parse("red = \"#ff0000\"\ntheme = \"Paper\"");
        assert_eq!((s.color(Id::Background), s.color(Id::Ansi1)), (0xffffff, 0xff0000));
        assert_eq!(s.int(Id::Theme), CUSTOM_THEME);
        assert!(Settings::parse(&s.write()).0.values == s.values);
    }

    #[test]
    fn clamps_and_rejects_wrong_types() {
        let mut s = Settings::default();
        s.set(Id::FontSize, Value::Int(-5));
        assert_eq!(s.int(Id::FontSize), 6);
        assert!(s.set(Id::FontSize, Value::Bool(true)).is_empty());
        s.set(Id::CursorShape, Value::Int(77));
        assert_eq!(s.int(Id::CursorShape), 2);
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#fff"), Some(0xffffff));
        assert_eq!(parse_color("1a2B3c"), Some(0x1a2b3c));
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("é12345"), None);
    }

    #[test]
    fn two_windows_do_not_undo_each_other() {
        let dir = env::temp_dir().join(format!("quill-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        let (mut a, mut b) = (Settings::default(), Settings::default());
        let ca = a.set(Id::FontSize, Value::Int(20));
        a.save(&path, &ca).unwrap();
        let cb = b.set(Id::Padding, Value::Int(4));
        b.save(&path, &cb).unwrap();
        let s = Settings::load(&path);
        assert_eq!((s.int(Id::FontSize), s.int(Id::Padding)), (20, 4));
        fs::remove_dir_all(dir).unwrap();
    }
}
