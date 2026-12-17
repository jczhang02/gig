//! Theme slots, the eight built-in palettes, the chip colours derived from
//! them and the contrast rules of docs/v2/TUI-DESIGN.md sections 2 and 14;
//! the terminal background query behind `theme = "auto"` (TUI-SPEC section
//! 7). User theme files live in `themes.rs`.

use gig_core::models::OrderStatus;
use ratatui::style::{Color, Modifier, Style};
use std::borrow::Cow;
use std::fs::File;
use std::io::Write;
use std::time::Duration;

/// A delivered order unpaid this many days is overdue (TUI-DESIGN.md section 2).
pub const OVERDUE_DAYS: i64 = 14;

/// Sixteen colour slots plus a name, and the chip colours derived from them
/// (TUI-DESIGN.md section 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub name: Cow<'static, str>,
    /// Page background.
    pub bg: Color,
    /// Tile fill.
    pub surface: Color,
    /// Selection band behind the selected row; never reverse video.
    pub sel: Color,
    /// Frames and the chart baseline. Decorative only.
    pub border: Color,
    /// Primary content.
    pub text: Color,
    /// Labels, headers, meta lines.
    pub muted: Color,
    /// Separators and placeholders; never the only carrier of a fact.
    pub dim: Color,
    /// The one accent: selection marker, focus, current, links.
    pub accent: Color,
    /// Key letters in hints and help.
    pub key: Color,
    /// Delivered and not yet paid; also refusals and errors.
    pub unpaid: Color,
    /// Paid, still inside the warranty period.
    pub warranty: Color,
    pub active: Color,
    pub queued: Color,
    /// Archived and cancelled.
    pub archived: Color,
    /// Chart bars of past months.
    pub bar: Color,
    /// Chart bar of the current month.
    pub bar_now: Color,
    // Private so it cannot be set apart from the slots it is derived from:
    // every way of making a theme ends with `with_chips`.
    chips: [(Color, Color); 5],
}

const fn rgb(hex: u32) -> Color {
    Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Slot names in file order; also the exact key set of a theme file.
pub const SLOTS: [&str; 16] = [
    "bg", "surface", "sel", "border", "text", "muted", "dim", "accent", "key", "unpaid",
    "warranty", "active", "queued", "archived", "bar", "bar_now",
];

pub const CHIP_SLOTS: [&str; 5] = ["unpaid", "warranty", "active", "queued", "archived"];

const NO_CHIPS: [(Color, Color); 5] = [(Color::Reset, Color::Reset); 5];

const CHIP_CONTRAST: f64 = 4.5;

// `t` moves in steps of 0.05 (TUI-DESIGN.md section 2), so 20 reach `text`.
const CHIP_STEPS: u8 = 20;

/// Palettes of TUI-DESIGN.md section 14.3 (the 2026-09-29 section 16.2 for
/// the slots it keeps).
impl Theme {
    pub const GIG_DARK: Theme = Theme {
        name: Cow::Borrowed("gig-dark"),
        bg: rgb(0x14161a),
        surface: rgb(0x1b1e23),
        sel: rgb(0x252a32),
        border: rgb(0x2c313a),
        text: rgb(0xdfe2e7),
        muted: rgb(0x9ba2ad),
        dim: rgb(0x6e7581),
        accent: rgb(0x7fc8b6),
        key: rgb(0xdfe2e7),
        unpaid: rgb(0xf26b63),
        warranty: rgb(0xe6a23c),
        active: rgb(0x8fc26a),
        queued: rgb(0x6ea8f2),
        archived: rgb(0x8d939d),
        bar: rgb(0x5f6874),
        bar_now: rgb(0x7fc8b6),
        chips: NO_CHIPS,
    }
    .with_chips();

    pub const GIG_LIGHT: Theme = Theme {
        name: Cow::Borrowed("gig-light"),
        bg: rgb(0xf7f6f2),
        surface: rgb(0xeeece5),
        sel: rgb(0xebe8df),
        border: rgb(0xd8d4c9),
        text: rgb(0x1f2328),
        muted: rgb(0x565c66),
        dim: rgb(0x7d838d),
        accent: rgb(0x1d7563),
        key: rgb(0x1f2328),
        unpaid: rgb(0xbf2f28),
        warranty: rgb(0x945600),
        active: rgb(0x2d6e1f),
        queued: rgb(0x1f5fc0),
        archived: rgb(0x626770),
        bar: rgb(0x898f99),
        bar_now: rgb(0x1d7563),
        chips: NO_CHIPS,
    }
    .with_chips();

    pub const CATPPUCCIN_MOCHA: Theme = Theme {
        name: Cow::Borrowed("catppuccin-mocha"),
        bg: rgb(0x1e1e2e),
        surface: rgb(0x181825),
        sel: rgb(0x313244),
        border: rgb(0x45475a),
        text: rgb(0xcdd6f4),
        muted: rgb(0xa6adc8),
        dim: rgb(0x7f849c),
        accent: rgb(0xcba6f7),
        key: rgb(0xcdd6f4),
        unpaid: rgb(0xf38ba8),
        warranty: rgb(0xfab387),
        active: rgb(0xa6e3a1),
        queued: rgb(0x89b4fa),
        archived: rgb(0x969cb4),
        bar: rgb(0x6c7086),
        bar_now: rgb(0xcba6f7),
        chips: NO_CHIPS,
    }
    .with_chips();

    pub const CATPPUCCIN_LATTE: Theme = Theme {
        name: Cow::Borrowed("catppuccin-latte"),
        bg: rgb(0xeff1f5),
        surface: rgb(0xe6e9ef),
        sel: rgb(0xdce0e8),
        border: rgb(0xbcc0cc),
        text: rgb(0x4c4f69),
        muted: rgb(0x5c5f77),
        dim: rgb(0x797c91),
        accent: rgb(0x7f2aef),
        key: rgb(0x4c4f69),
        unpaid: rgb(0xc30f36),
        warranty: rgb(0x9e4d00),
        active: rgb(0x28721c),
        queued: rgb(0x0a54e6),
        archived: rgb(0x5e6170),
        bar: rgb(0x86899d),
        bar_now: rgb(0x7f2aef),
        chips: NO_CHIPS,
    }
    .with_chips();

    pub const TOKYONIGHT: Theme = Theme {
        name: Cow::Borrowed("tokyonight"),
        bg: rgb(0x1a1b26),
        surface: rgb(0x16161e),
        sel: rgb(0x232538),
        border: rgb(0x3b4261),
        text: rgb(0xc0caf5),
        muted: rgb(0xa9b1d6),
        dim: rgb(0x737aa2),
        accent: rgb(0xbb9af7),
        key: rgb(0xc0caf5),
        unpaid: rgb(0xf7768e),
        warranty: rgb(0xe0af68),
        active: rgb(0x9ece6a),
        queued: rgb(0x7aa2f7),
        archived: rgb(0x848cb1),
        bar: rgb(0x5c6592),
        bar_now: rgb(0xbb9af7),
        chips: NO_CHIPS,
    }
    .with_chips();

    pub const GRUVBOX_DARK: Theme = Theme {
        name: Cow::Borrowed("gruvbox-dark"),
        bg: rgb(0x282828),
        surface: rgb(0x1d2021),
        sel: rgb(0x3c3836),
        border: rgb(0x504945),
        text: rgb(0xebdbb2),
        muted: rgb(0xbdae93),
        dim: rgb(0x928374),
        accent: rgb(0x8ec07c),
        key: rgb(0xebdbb2),
        unpaid: rgb(0xfe7c6b),
        warranty: rgb(0xfabd2f),
        active: rgb(0xb8bb26),
        queued: rgb(0x89a99c),
        archived: rgb(0xb0a290),
        bar: rgb(0x7c6f64),
        bar_now: rgb(0x8ec07c),
        chips: NO_CHIPS,
    }
    .with_chips();

    pub const NORD: Theme = Theme {
        name: Cow::Borrowed("nord"),
        bg: rgb(0x2e3440),
        surface: rgb(0x3b4252),
        sel: rgb(0x3a4150),
        border: rgb(0x4c566a),
        text: rgb(0xeceff4),
        muted: rgb(0xd8dee9),
        dim: rgb(0x8a95ab),
        accent: rgb(0xc4a6bd),
        key: rgb(0xeceff4),
        unpaid: rgb(0xed969c),
        warranty: rgb(0xebcb8b),
        active: rgb(0xa3be8c),
        queued: rgb(0x93b2cd),
        archived: rgb(0xa6b0c1),
        bar: rgb(0x717e98),
        bar_now: rgb(0xc4a6bd),
        chips: NO_CHIPS,
    }
    .with_chips();

    pub const DRACULA: Theme = Theme {
        name: Cow::Borrowed("dracula"),
        bg: rgb(0x282a36),
        surface: rgb(0x21222c),
        sel: rgb(0x33364a),
        border: rgb(0x44475a),
        text: rgb(0xf8f8f2),
        muted: rgb(0xc3c6d9),
        dim: rgb(0x7181ae),
        accent: rgb(0xbd93f9),
        key: rgb(0xf8f8f2),
        unpaid: rgb(0xff7878),
        warranty: rgb(0xffb86c),
        active: rgb(0x50fa7b),
        queued: rgb(0x8be9fd),
        archived: rgb(0x9aa0bd),
        bar: rgb(0x6272a4),
        bar_now: rgb(0xbd93f9),
        chips: NO_CHIPS,
    }
    .with_chips();

    /// Built-ins in cycling and listing order; the first is the default.
    pub const BUILTIN: [Theme; 8] = [
        Self::GIG_DARK,
        Self::GIG_LIGHT,
        Self::CATPPUCCIN_MOCHA,
        Self::CATPPUCCIN_LATTE,
        Self::TOKYONIGHT,
        Self::GRUVBOX_DARK,
        Self::NORD,
        Self::DRACULA,
    ];

    /// Short aliases kept for the render tests.
    pub const DARK: Theme = Self::GIG_DARK;
    pub const LIGHT: Theme = Self::GIG_LIGHT;

    pub const DEFAULT_NAME: &'static str = "gig-dark";

    /// A built-in by name.
    pub fn builtin(name: &str) -> Option<Theme> {
        Self::BUILTIN.into_iter().find(|t| t.name == name)
    }

    /// The colour of one slot by its file key.
    pub fn slot(&self, key: &str) -> Option<Color> {
        Some(match key {
            "bg" => self.bg,
            "surface" => self.surface,
            "sel" => self.sel,
            "border" => self.border,
            "text" => self.text,
            "muted" => self.muted,
            "dim" => self.dim,
            "accent" => self.accent,
            "key" => self.key,
            "unpaid" => self.unpaid,
            "warranty" => self.warranty,
            "active" => self.active,
            "queued" => self.queued,
            "archived" => self.archived,
            "bar" => self.bar,
            "bar_now" => self.bar_now,
            _ => return None,
        })
    }

    /// Mutable access to one slot by its file key. A caller that changes a
    /// status hue, `bg` or `text` ends with `with_chips`.
    pub(crate) fn slot_mut(&mut self, key: &str) -> Option<&mut Color> {
        Some(match key {
            "bg" => &mut self.bg,
            "surface" => &mut self.surface,
            "sel" => &mut self.sel,
            "border" => &mut self.border,
            "text" => &mut self.text,
            "muted" => &mut self.muted,
            "dim" => &mut self.dim,
            "accent" => &mut self.accent,
            "key" => &mut self.key,
            "unpaid" => &mut self.unpaid,
            "warranty" => &mut self.warranty,
            "active" => &mut self.active,
            "queued" => &mut self.queued,
            "archived" => &mut self.archived,
            "bar" => &mut self.bar,
            "bar_now" => &mut self.bar_now,
            _ => return None,
        })
    }

    // `const` so the built-ins carry their chips as constants and nothing
    // recomputes contrast while drawing.
    pub(crate) const fn with_chips(mut self) -> Self {
        let share = fill_share(self.bg);
        let hues = [
            self.unpaid,
            self.warranty,
            self.active,
            self.queued,
            self.archived,
        ];
        let mut i = 0;
        while i < hues.len() {
            let (fg, fill, _) = derive_chip(hues[i], self.bg, self.text, share);
            self.chips[i] = (fg, fill);
            i += 1;
        }
        self
    }

    pub fn chip(&self, status: OrderStatus) -> (Color, Color) {
        self.chips[match status {
            OrderStatus::Delivered => 0,
            OrderStatus::Paid => 1,
            OrderStatus::InProgress => 2,
            OrderStatus::Queued => 3,
            OrderStatus::Archived | OrderStatus::Cancelled => 4,
        }]
    }

    pub fn base(&self) -> Style {
        Style::new().fg(self.text).bg(self.bg)
    }

    pub fn text(&self) -> Style {
        Style::new().fg(self.text)
    }

    /// Label ink.
    pub fn muted(&self) -> Style {
        Style::new().fg(self.muted)
    }

    /// Titles and headings: bold `text` (accent is for markers only).
    pub fn title(&self) -> Style {
        Style::new().fg(self.text).add_modifier(Modifier::BOLD)
    }

    /// Separators, empty-cell dots, placeholders.
    pub fn dim(&self) -> Style {
        Style::new().fg(self.dim)
    }

    pub fn accent(&self) -> Style {
        Style::new().fg(self.accent)
    }

    /// Links (Short Links, Pan Shares, URLs): underlined `accent`;
    /// underline means "link" and nothing else (TUI-DESIGN section 3).
    pub fn link(&self) -> Style {
        Style::new()
            .fg(self.accent)
            .add_modifier(Modifier::UNDERLINED)
    }

    pub fn key(&self) -> Style {
        Style::new().fg(self.key).add_modifier(Modifier::BOLD)
    }

    /// Refusals and errors use `unpaid` (section 2).
    pub fn error(&self) -> Style {
        Style::new().fg(self.unpaid)
    }

    pub fn border(&self) -> Style {
        Style::new().fg(self.border)
    }

    pub fn selected(&self) -> Style {
        Style::new().bg(self.sel)
    }

    /// The first rule of TUI-DESIGN.md section 14.4 this theme breaks, as a
    /// sentence (`muted 3.9:1 on sel, needs 4.5`); `None` when all pass.
    pub fn contrast_failure(&self) -> Option<String> {
        contrast::failures(self).into_iter().next()
    }
}

const fn fill_share(bg: Color) -> f64 {
    match Appearance::of(bg) {
        Appearance::Dark => 0.20,
        Appearance::Light => 0.16,
    }
}

// The step count comes back too, for the test that holds the built-ins to
// `t <= 0.35`.
const fn derive_chip(hue: Color, bg: Color, text: Color, share: f64) -> (Color, Color, u8) {
    let fill = mix(hue, bg, share);
    let mut step = 0;
    while step <= CHIP_STEPS {
        let fg = mix(text, hue, step as f64 / CHIP_STEPS as f64);
        if contrast::ratio(fg, fill) >= CHIP_CONTRAST {
            return (fg, fill, step);
        }
        step += 1;
    }
    (text, fill, CHIP_STEPS)
}

const fn mix(a: Color, b: Color, t: f64) -> Color {
    let (a, b) = (channels(a), channels(b));
    Color::Rgb(
        mix_channel(a.0, b.0, t),
        mix_channel(a.1, b.1, t),
        mix_channel(a.2, b.2, t),
    )
}

const fn mix_channel(x: u8, y: u8, t: f64) -> u8 {
    (x as f64 * t + y as f64 * (1.0 - t) + 0.5) as u8
}

const fn channels(c: Color) -> (u8, u8, u8) {
    match c {
        Color::Rgb(r, g, b) => (r, g, b),
        _ => (0, 0, 0),
    }
}

/// How the terminal shows colour (TUI-DESIGN.md section 14.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    TrueColor,
    /// Slots quantised to the nearest xterm-256 index.
    Indexed,
    /// `NO_COLOR`: every slot is the terminal default.
    NoColor,
}

impl ColorMode {
    /// From `NO_COLOR` and `COLORTERM`, read through `env`.
    pub fn detect(env: impl Fn(&str) -> Option<String>) -> Self {
        if env("NO_COLOR").is_some_and(|v| !v.is_empty()) {
            return ColorMode::NoColor;
        }
        match env("COLORTERM").as_deref() {
            Some("truecolor") | Some("24bit") => ColorMode::TrueColor,
            _ => ColorMode::Indexed,
        }
    }
}

impl Theme {
    /// This theme as `mode` draws it. Chips are mapped like the slots, after
    /// being derived from the full-colour slots.
    pub fn for_mode(&self, mode: ColorMode) -> Theme {
        let mut t = self.clone();
        match mode {
            ColorMode::TrueColor => t,
            ColorMode::NoColor => {
                for key in SLOTS {
                    if let Some(c) = t.slot_mut(key) {
                        *c = Color::Reset;
                    }
                }
                t.chips = t.chips.map(|_| (Color::Reset, Color::Reset));
                t
            }
            ColorMode::Indexed => self.indexed(),
        }
    }

    // Nearest-index quantising alone can put the tiles on the page's index
    // (surface == bg), a chip on the selection band, or text under 4.5:1.
    // Each slot takes the nearest index that keeps its rules of 14.4 given
    // the slots already placed: the grounds first, then the inks on them.
    fn indexed(&self) -> Theme {
        use contrast::ratio;
        let mut t = self.clone();
        t.bg = quantise(self.bg);
        let bg = t.bg;
        t.surface = nearest_where(self.surface, |q| {
            q != bg && (1.04..=1.40).contains(&ratio(q, bg))
        });
        t.sel = nearest_where(self.sel, |q| {
            q != bg && (1.10..=1.40).contains(&ratio(q, bg))
        });
        t.border = quantise(self.border);
        let grounds = [t.bg, t.sel, t.surface];
        let reads = |q: Color, min: f64| grounds.iter().all(|&g| ratio(q, g) >= min);
        t.dim = nearest_where(self.dim, |q| reads(q, 3.0));
        let dim = t.dim;
        t.muted = nearest_where(self.muted, |q| reads(q, 4.5) && ratio(q, dim) >= 1.4);
        for key in ["text", "key", "archived"] {
            let want = self.slot(key).expect("known slot");
            *t.slot_mut(key).expect("known slot") = nearest_where(want, |q| reads(q, 4.5));
        }
        t.accent = nearest_where(self.accent, |q| reads(q, 4.5));
        // The four hues stay apart from each other and from the accent.
        let mut taken = vec![t.accent];
        for key in ["unpaid", "warranty", "active", "queued"] {
            let want = self.slot(key).expect("known slot");
            let q = nearest_where(want, |q| reads(q, 4.5) && !taken.contains(&q));
            taken.push(q);
            *t.slot_mut(key).expect("known slot") = q;
        }
        t.bar = nearest_where(self.bar, |q| ratio(q, bg) >= 3.0);
        let bar = t.bar;
        t.bar_now = nearest_where(self.bar_now, |q| q != bar && ratio(q, bg) >= 3.0);
        let sel = t.sel;
        t.chips = self.chips.map(|(fg, fill)| {
            let fill = nearest_where(fill, |q| q != sel);
            (nearest_where(fg, |q| ratio(q, fill) >= CHIP_CONTRAST), fill)
        });
        t
    }

    /// True under `NO_COLOR` (slots are `Reset`).
    pub fn no_color(&self) -> bool {
        self.text == Color::Reset
    }
}

/// The sRGB value of xterm-256 index `i` in the cube (16..231) or the grey
/// ramp (232..255); the 16 system colours vary by terminal, so `None`.
pub const fn index_rgb(i: u8) -> Option<(u8, u8, u8)> {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match i {
        16..=231 => {
            let n = (i - 16) as usize;
            Some((LEVELS[n / 36], LEVELS[(n / 6) % 6], LEVELS[n % 6]))
        }
        232..=255 => {
            let v = 8 + 10 * (i - 232);
            Some((v, v, v))
        }
        _ => None,
    }
}

// Indexed colours nearest `c` first, by squared distance in sRGB.
fn by_distance(c: Color) -> Vec<Color> {
    let Color::Rgb(r, g, b) = c else {
        return vec![c];
    };
    let mut all: Vec<(i32, u8)> = (16..=255u8)
        .filter_map(|i| {
            let (x, y, z) = index_rgb(i)?;
            let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
            Some((d(x, r) + d(y, g) + d(z, b), i))
        })
        .collect();
    all.sort();
    all.into_iter().map(|(_, i)| Color::Indexed(i)).collect()
}

// The nearest index that keeps `ok`, else the nearest: 256 colours keep
// the rules of 14.4 where the palette allows (14.5).
fn nearest_where(c: Color, ok: impl Fn(Color) -> bool) -> Color {
    let candidates = by_distance(c);
    candidates
        .iter()
        .copied()
        .find(|&q| ok(q))
        .unwrap_or_else(|| quantise(c))
}

/// The nearest xterm-256 colour (cube 16..231 or grey ramp 232..255) by
/// squared distance in sRGB.
pub fn quantise(c: Color) -> Color {
    let Color::Rgb(r, g, b) = c else { return c };
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let near = |v: u8| {
        (0..6)
            .min_by_key(|&i| (i32::from(LEVELS[i]) - i32::from(v)).abs())
            .unwrap_or(0)
    };
    let dist = |x: (u8, u8, u8)| {
        let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        d(x.0, r) + d(x.1, g) + d(x.2, b)
    };
    let (ri, gi, bi) = (near(r), near(g), near(b));
    let cube = (LEVELS[ri], LEVELS[gi], LEVELS[bi]);
    let cube_idx = 16 + 36 * ri + 6 * gi + bi;
    let grey_i = (0..24)
        .min_by_key(|&i| dist((8 + 10 * i, 8 + 10 * i, 8 + 10 * i)))
        .unwrap_or(0);
    let grey = 8 + 10 * grey_i;
    if dist((grey, grey, grey)) < dist(cube) {
        Color::Indexed(232 + grey_i)
    } else {
        Color::Indexed(cube_idx as u8)
    }
}

/// WCAG 2 relative luminance and contrast, and the thresholds of
/// TUI-DESIGN.md section 14.4.
pub mod contrast {
    use super::{Theme, CHIP_CONTRAST, CHIP_SLOTS};
    use ratatui::style::Color;

    // `f64::powf` is not `const`, and the built-ins derive their chips at
    // compile time. `x^2.4` is `x² · (x²)^(1/5)`; Newton's method for the
    // fifth root, started above it, falls monotonically, so it stops when
    // it no longer falls.
    pub(crate) const fn pow_2_4(x: f64) -> f64 {
        let a = x * x;
        if a <= 0.0 {
            return 0.0;
        }
        let mut y = 1.0;
        let mut i = 0;
        while i < 100 {
            let y4 = y * y * y * y;
            let next = y - (y4 * y - a) / (5.0 * y4);
            if next >= y {
                break;
            }
            y = next;
            i += 1;
        }
        a * y
    }

    const fn channel(c: u8) -> f64 {
        let x = c as f64 / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            pow_2_4((x + 0.055) / 1.055)
        }
    }

    /// Relative luminance of an RGB or a 256-colour index (16..255); other
    /// colours count as black.
    pub const fn luminance(c: Color) -> f64 {
        let (r, g, b) = match c {
            Color::Rgb(r, g, b) => (r, g, b),
            Color::Indexed(i) => match super::index_rgb(i) {
                Some(rgb) => rgb,
                None => return 0.0,
            },
            _ => return 0.0,
        };
        0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }

    /// Contrast ratio, 1.0 to 21.0.
    pub const fn ratio(a: Color, b: Color) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Slots read as text: 4.5:1 on `bg`, `sel` and `surface`.
    pub const TEXT_SLOTS: [&str; 9] = [
        "text", "muted", "accent", "key", "unpaid", "warranty", "active", "queued", "archived",
    ];

    /// Every broken rule, in the order of section 14.4.
    pub fn failures(t: &Theme) -> Vec<String> {
        let mut out = Vec::new();
        let slot = |k: &str| t.slot(k).expect("known slot");
        let grounds = ["bg", "sel", "surface"];
        let mut need = |fg: &str, bg: &str, min: f64| {
            let r = ratio(slot(fg), slot(bg));
            if r < min {
                out.push(format!("{fg} {r:.2}:1 on {bg}, needs {min}"));
            }
        };
        for fg in TEXT_SLOTS {
            for bg in grounds {
                need(fg, bg, 4.5);
            }
        }
        for bg in grounds {
            need("dim", bg, 3.0);
        }
        need("bar", "bg", 3.0);
        need("bar_now", "bg", 3.0);
        need("muted", "dim", 1.4);
        let mut within = |name: &str, r: f64, lo: f64, hi: f64| {
            if !(lo..=hi).contains(&r) {
                out.push(format!("{name} {r:.2}:1 on bg, needs {lo} to {hi}"));
            }
        };
        within("sel", ratio(t.sel, t.bg), 1.10, 1.40);
        within("surface", ratio(t.surface, t.bg), 1.04, 1.40);
        for (hue, (fg, fill)) in CHIP_SLOTS.iter().zip(t.chips) {
            let r = ratio(fg, fill);
            if r < CHIP_CONTRAST {
                out.push(format!("{hue} chip {r:.2}:1, needs {CHIP_CONTRAST}"));
            }
        }
        let hues = ["unpaid", "warranty", "active", "queued"];
        for (i, a) in hues.iter().enumerate() {
            for b in &hues[i + 1..] {
                if slot(a) == slot(b) {
                    out.push(format!("{a} equals {b}"));
                }
            }
            if slot(a) == t.accent {
                out.push(format!("{a} equals accent"));
            }
        }
        if t.bar_now == t.bar {
            out.push("bar_now equals bar".into());
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Dark,
    Light,
}

impl Appearance {
    pub const fn of(c: Color) -> Self {
        if contrast::luminance(c) < 0.5 {
            Appearance::Dark
        } else {
            Appearance::Light
        }
    }
}

// A slow link (ssh) can take far longer than a frame to answer, and a
// reply that comes after the wait would reach crossterm as keys. The wait
// ends at the DA1 reply, so this cap only costs time on a terminal that
// answers nothing at all.
pub const BACKGROUND_TIMEOUT: Duration = Duration::from_millis(1000);

// DA1 (`CSI c`) follows OSC 11 because every terminal answers it, and
// answers in order: its reply ends the wait, so a terminal without OSC 11
// costs one round trip instead of the whole timeout, and an OSC 11 reply is
// never left for crossterm, which would read it as keys. When the cap ends
// the wait first, what came of the reply so far is flushed from the tty;
// the event loop drops what comes later (`LateReply`).
const BACKGROUND_QUERY: &[u8] = b"\x1b]11;?\x1b\\\x1b[c";

// The tty must be in raw mode, or the reply waits for a newline, and nobody
// else may read it, or the reply is lost (crossterm reads the same tty).
pub fn detect_background(tty: &File, timeout: Duration) -> Option<Appearance> {
    let mut out = tty;
    out.write_all(BACKGROUND_QUERY).ok()?;
    out.flush().ok()?;
    let reply = read_reply(tty, timeout);
    parse_background(&reply).map(Appearance::of)
}

#[cfg(unix)]
fn read_reply(tty: &File, timeout: Duration) -> Vec<u8> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    let deadline = std::time::Instant::now() + timeout;
    let mut reply = Vec::new();
    let mut buf = [0u8; 256];
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if has_da1_reply(&reply) {
            return reply;
        }
        if left.is_zero() {
            // SAFETY: tcflush only reads the descriptor, which is open.
            unsafe { libc::tcflush(tty.as_raw_fd(), libc::TCIFLUSH) };
            return reply;
        }
        // Rounded up, so a wait never ends before the deadline.
        let ms = libc::c_int::try_from(left.as_micros().div_ceil(1000)).unwrap_or(libc::c_int::MAX);
        let mut fd = libc::pollfd {
            fd: tty.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll reads and writes one pollfd through the pointer,
        // which points at a live local, and the count says one.
        let ready = unsafe { libc::poll(&mut fd, 1, ms) };
        if ready == 0
            || (ready < 0
                && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted)
        {
            continue;
        }
        if ready < 0 {
            return reply;
        }
        match (&mut &*tty).read(&mut buf) {
            Ok(0) | Err(_) => return reply,
            Ok(n) => reply.extend_from_slice(&buf[..n]),
        }
    }
}

#[cfg(not(unix))]
fn read_reply(_tty: &File, _timeout: Duration) -> Vec<u8> {
    Vec::new()
}

fn has_da1_reply(bytes: &[u8]) -> bool {
    const HEAD: &[u8] = b"\x1b[?";
    let Some(at) = bytes.windows(HEAD.len()).position(|w| w == HEAD) else {
        return false;
    };
    let rest = &bytes[at + HEAD.len()..];
    rest.iter().find(|b| !(b.is_ascii_digit() || **b == b';')) == Some(&b'c')
}

// Bytes around the reply (keys typed meanwhile, the DA1 reply) are skipped.
pub fn parse_background(bytes: &[u8]) -> Option<Color> {
    const HEAD: &[u8] = b"\x1b]11;rgb:";
    let at = bytes.windows(HEAD.len()).position(|w| w == HEAD)?;
    let rest = &bytes[at + HEAD.len()..];
    let end = rest.iter().position(|&b| b == 0x07 || b == 0x1b)?;
    if rest[end] == 0x1b && rest.get(end + 1) != Some(&b'\\') {
        return None;
    }
    let body = std::str::from_utf8(&rest[..end]).ok()?;
    let mut parts = body.split('/').map(hex_channel);
    let (r, g, b) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() {
        return None;
    }
    Some(Color::Rgb(r, g, b))
}

fn hex_channel(hex: &str) -> Option<u8> {
    if !(1..=4).contains(&hex.len()) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    let max = (1u32 << (4 * hex.len())) - 1;
    u8::try_from((v * 255 + max / 2) / max).ok()
}

#[cfg(test)]
mod tests {
    use super::contrast::{failures, pow_2_4, ratio};
    use super::*;

    #[test]
    fn builtins_in_order_with_unique_names() {
        let names: Vec<_> = Theme::BUILTIN.iter().map(|t| t.name.to_string()).collect();
        assert_eq!(
            names,
            [
                "gig-dark",
                "gig-light",
                "catppuccin-mocha",
                "catppuccin-latte",
                "tokyonight",
                "gruvbox-dark",
                "nord",
                "dracula"
            ]
        );
        assert_eq!(Theme::builtin("nord").unwrap(), Theme::NORD);
        assert!(Theme::builtin("nrod").is_none());
        assert_eq!(Theme::BUILTIN[0].name, Theme::DEFAULT_NAME);
    }

    #[test]
    fn const_power_matches_powf() {
        for i in 0..=1000 {
            let x = f64::from(i) / 1000.0;
            let (got, want) = (pow_2_4(x), x.powf(2.4));
            assert!((got - want).abs() < 1e-12, "{x}: {got} vs {want}");
        }
    }

    #[test]
    fn contrast_matches_the_design_doc() {
        // Spot checks against the 2026-09-29 TUI-DESIGN.md section 16.3.
        let t = Theme::GIG_DARK;
        assert_eq!(format!("{:.2}", ratio(t.text, t.bg)), "13.95");
        assert_eq!(format!("{:.2}", ratio(t.dim, t.sel)), "3.11");
        let n = Theme::NORD;
        assert_eq!(format!("{:.2}", ratio(n.accent, n.sel)), "4.65");
        assert_eq!(
            format!("{:.2}", ratio(rgb(0xffffff), rgb(0x000000))),
            "21.00"
        );
    }

    // 14.5: 256 colours keep the rules of 14.4, so tiles do not vanish
    // into the page and chip text stays readable.
    #[test]
    fn builtin_themes_meet_contrast_in_256_colours() {
        for t in Theme::BUILTIN {
            let q = t.for_mode(ColorMode::Indexed);
            assert_eq!(failures(&q), Vec::<String>::new(), "{}", t.name);
            assert_ne!(q.surface, q.bg, "{}", t.name);
            for (_, fill) in q.chips {
                assert_ne!(fill, q.sel, "{}", t.name);
            }
        }
    }

    #[test]
    fn builtin_themes_meet_contrast() {
        for t in Theme::BUILTIN {
            assert_eq!(failures(&t), Vec::<String>::new(), "{}", t.name);
            assert!(t.contrast_failure().is_none());
            // The surface values of section 14.3 measure 1.05 to 1.24.
            let s = ratio(t.surface, t.bg);
            assert!((1.05..=1.25).contains(&s), "{} surface {s:.3}", t.name);
        }
    }

    // Expected values computed apart from this code (Python, same rule),
    // so the test does not check the implementation against itself.
    #[test]
    fn chips_follow_the_rule() {
        let want: [(&str, [(u32, u32); 5]); 8] = [
            (
                "gig-dark",
                [
                    (0xf26b63, 0x402729),
                    (0xe6a23c, 0x3e3221),
                    (0x8fc26a, 0x2d382a),
                    (0x6ea8f2, 0x263345),
                    (0x9197a1, 0x2c2f34),
                ],
            ),
            (
                "gig-light",
                [
                    (0xaf2e28, 0xeed6d2),
                    (0x8e5302, 0xe7dccb),
                    (0x2d6e1f, 0xd7e0d0),
                    (0x1f5cb8, 0xd4deea),
                    (0x5b6069, 0xdfdfdd),
                ],
            ),
            (
                "catppuccin-mocha",
                [
                    (0xf38ba8, 0x493446),
                    (0xfab387, 0x4a3c40),
                    (0xa6e3a1, 0x394545),
                    (0x89b4fa, 0x333c57),
                    (0x9ca2ba, 0x363749),
                ],
            ),
            (
                "catppuccin-latte",
                [
                    (0xb1193e, 0xe8cdd6),
                    (0x924d10, 0xe2d7ce),
                    (0x2f6b2b, 0xcfddd2),
                    (0x1453d3, 0xcad8f3),
                    (0x5c5f6f, 0xd8dae0),
                ],
            ),
            (
                "tokyonight",
                [
                    (0xf7768e, 0x462d3b),
                    (0xe0af68, 0x423933),
                    (0x9ece6a, 0x343f34),
                    (0x7aa2f7, 0x2d3650),
                    (0x939cc2, 0x2f3242),
                ],
            ),
            (
                "gruvbox-dark",
                [
                    (0xfa8f79, 0x533935),
                    (0xfabd2f, 0x524629),
                    (0xb8bb26, 0x454528),
                    (0x9db3a0, 0x3b423f),
                    (0xb9ab95, 0x43403d),
                ],
            ),
            (
                "nord",
                [
                    (0xedacb2, 0x544852),
                    (0xebcb8b, 0x54524f),
                    (0xb2c8a1, 0x45504f),
                    (0xa9c1d7, 0x424d5c),
                    (0xb8c0ce, 0x464d5a),
                ],
            ),
            (
                "dracula",
                [
                    (0xfe8b8a, 0x533a43),
                    (0xffb86c, 0x534641),
                    (0x50fa7b, 0x305444),
                    (0x8be9fd, 0x3c505e),
                    (0xadb2c8, 0x3f4251),
                ],
            ),
        ];
        let statuses = [
            OrderStatus::Delivered,
            OrderStatus::Paid,
            OrderStatus::InProgress,
            OrderStatus::Queued,
            OrderStatus::Archived,
        ];
        for (name, chips) in want {
            let t = Theme::builtin(name).unwrap();
            for (status, (fg, fill)) in statuses.iter().zip(chips) {
                assert_eq!(t.chip(*status), (rgb(fg), rgb(fill)), "{name} {status:?}");
            }
            assert_eq!(
                t.chip(OrderStatus::Cancelled),
                t.chip(OrderStatus::Archived)
            );
        }
    }

    // TUI-DESIGN.md section 2: with `t <= 0.35` the hue stays recognisable.
    #[test]
    fn chip_text_stays_close_to_the_hue() {
        for t in Theme::BUILTIN {
            let share = fill_share(t.bg);
            for key in CHIP_SLOTS {
                let hue = t.slot(key).unwrap();
                let (fg, fill, steps) = derive_chip(hue, t.bg, t.text, share);
                assert!(
                    steps <= 7,
                    "{} {key}: t = {}",
                    t.name,
                    f64::from(steps) / 20.0
                );
                assert!(ratio(fg, fill) >= 4.5, "{} {key}", t.name);
                assert_eq!(fill, mix(hue, t.bg, share));
            }
        }
        assert_eq!(fill_share(Theme::GIG_LIGHT.bg), 0.16);
        assert_eq!(fill_share(Theme::NORD.bg), 0.20);
    }

    #[test]
    fn chip_text_falls_back_to_text_when_no_mix_reaches() {
        let grey = rgb(0x777777);
        let (fg, fill, steps) = derive_chip(grey, grey, grey, 0.20);
        assert_eq!((fg, fill, steps), (grey, grey, CHIP_STEPS));
    }

    #[test]
    fn colour_modes() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(
            ColorMode::detect(env(&[("COLORTERM", "truecolor")])),
            ColorMode::TrueColor
        );
        assert_eq!(
            ColorMode::detect(env(&[("COLORTERM", "24bit")])),
            ColorMode::TrueColor
        );
        assert_eq!(ColorMode::detect(env(&[])), ColorMode::Indexed);
        assert_eq!(
            ColorMode::detect(env(&[("NO_COLOR", "1"), ("COLORTERM", "truecolor")])),
            ColorMode::NoColor
        );
        assert_eq!(
            ColorMode::detect(env(&[("NO_COLOR", "")])),
            ColorMode::Indexed
        );
        assert_eq!(quantise(rgb(0x000000)), Color::Indexed(16));
        assert_eq!(quantise(rgb(0xffffff)), Color::Indexed(231));
        assert_eq!(quantise(rgb(0x14161a)), Color::Indexed(233));
        assert_eq!(quantise(rgb(0xff0000)), Color::Indexed(196));
        let q = Theme::GIG_DARK.for_mode(ColorMode::Indexed);
        assert!(matches!(q.accent, Color::Indexed(_)));
        assert!(matches!(q.active, Color::Indexed(_)));
        // Chips come from the full-colour ones: the fill quantised, the
        // label the nearest index that still reads on it.
        let (_, fill) = Theme::GIG_DARK.chip(OrderStatus::Delivered);
        let (qfg, qfill) = q.chip(OrderStatus::Delivered);
        assert_eq!(qfill, quantise(fill));
        assert!(contrast::ratio(qfg, qfill) >= 4.5);
        let n = Theme::GIG_DARK.for_mode(ColorMode::NoColor);
        assert!(n.no_color() && n.bg == Color::Reset && n.unpaid == Color::Reset);
        assert_eq!(n.chip(OrderStatus::Paid), (Color::Reset, Color::Reset));
        assert!(!Theme::GIG_DARK.no_color());
    }

    #[test]
    fn a_failing_theme_names_the_rule() {
        let mut t = Theme::GIG_DARK;
        t.muted = t.bg;
        assert_eq!(
            t.contrast_failure().unwrap(),
            "muted 1.00:1 on bg, needs 4.5"
        );

        let mut t = Theme::GIG_DARK;
        t.surface = t.bg;
        assert_eq!(failures(&t), ["surface 1.00:1 on bg, needs 1.04 to 1.4"]);

        let mut t = Theme::GIG_DARK;
        t.active = t.accent;
        assert_eq!(failures(&t), ["active equals accent"]);
        t.active = t.queued;
        assert_eq!(failures(&t), ["active equals queued"]);

        // A text colour that cannot reach 4.5:1 on a fill of the hue.
        let mut t = Theme::GIG_DARK;
        t.text = rgb(0x5a5a5a);
        t.key = t.text;
        let t = t.with_chips();
        let chip: Vec<String> = failures(&t)
            .into_iter()
            .filter(|f| f.contains("chip"))
            .collect();
        assert!(
            chip.iter().any(|f| f.starts_with("archived chip ")),
            "{chip:?}"
        );
    }

    #[test]
    fn appearance_splits_at_half_luminance() {
        assert_eq!(Appearance::of(rgb(0xbbbbbb)), Appearance::Dark);
        assert_eq!(Appearance::of(rgb(0xbcbcbc)), Appearance::Light);
        assert_eq!(Appearance::of(rgb(0x1e1e2e)), Appearance::Dark);
        assert_eq!(Appearance::of(rgb(0xffffff)), Appearance::Light);
    }

    #[test]
    fn osc11_replies_parse() {
        let rgb8 = |r, g, b| Some(Color::Rgb(r, g, b));
        let cases: [(&[u8], Option<Color>); 20] = [
            (b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\", rgb8(0x1e, 0x1e, 0x2e)),
            (b"\x1b]11;rgb:1e1e/1e1e/2e2e\x07", rgb8(0x1e, 0x1e, 0x2e)),
            (b"\x1b]11;rgb:ffff/ffff/ffff\x07", rgb8(0xff, 0xff, 0xff)),
            (b"\x1b]11;rgb:f/0/8\x07", rgb8(0xff, 0x00, 0x88)),
            (b"\x1b]11;rgb:ff/fe/00\x1b\\", rgb8(0xff, 0xfe, 0x00)),
            (b"\x1b]11;rgb:fff/000/888\x1b\\", rgb8(0xff, 0x00, 0x88)),
            (b"\x1b]11;rgb:F7F7/f6f6/F2f2\x07", rgb8(0xf7, 0xf6, 0xf2)),
            (b"\x1b]11;rgb:1e1e/1e/2\x07", rgb8(0x1e, 0x1e, 0x22)),
            // Typed keys before it, the DA1 reply after it.
            (
                b"jj\x1b]11;rgb:0000/0000/0000\x1b\\\x1b[?62;22c",
                rgb8(0, 0, 0),
            ),
            (b"\x1b[?62;22c", None),
            (b"", None),
            (b"\x1b]11;rgb:1e1e/1e1e/2e2e", None),
            (b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b", None),
            (b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b[?62c", None),
            (b"\x1b]11;rgb:1e1e1/1e1e/2e2e\x07", None),
            (b"\x1b]11;rgb:1e1e/1e1e\x07", None),
            (b"\x1b]11;rgb:1e1e/1e1e/2e2e/ffff\x07", None),
            (b"\x1b]11;rgb:1e1e//2e2e\x07", None),
            (b"\x1b]11;rgb:1g1e/1e1e/2e2e\x07", None),
            (b"\x1b]10;rgb:ffff/ffff/ffff\x07", None),
        ];
        for (reply, want) in cases {
            assert_eq!(
                parse_background(reply),
                want,
                "{:?}",
                String::from_utf8_lossy(reply)
            );
        }
        assert_eq!(
            parse_background(b"\x1b]11;rgba:0000/0000/0000/ffff\x07"),
            None,
            "only rgb:"
        );
    }

    #[test]
    fn da1_replies_end_the_wait() {
        assert!(has_da1_reply(b"\x1b[?62;22c"));
        assert!(has_da1_reply(b"\x1b]11;rgb:0/0/0\x07\x1b[?1;2c"));
        assert!(!has_da1_reply(b"\x1b[?62;22"));
        assert!(!has_da1_reply(b"\x1b]11;rgb:0/0/0\x07"));
        assert!(!has_da1_reply(b"\x1b[?1u"));
    }

    // Raw mode, as the dashboard leaves its tty: in canonical mode the
    // reply would wait for a newline.
    #[cfg(unix)]
    fn pty() -> (File, File) {
        use std::os::fd::FromRawFd;
        let (mut terminal, mut program) = (0, 0);
        // SAFETY: openpty writes two descriptors through the first two
        // pointers, which point at live locals; the others may be null.
        let rc = unsafe {
            libc::openpty(
                &mut terminal,
                &mut program,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, 0, "openpty: {}", std::io::Error::last_os_error());
        // SAFETY: the termios is fully written by tcgetattr before use, and
        // `program` is the open descriptor openpty returned.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            assert_eq!(libc::tcgetattr(program, &mut t), 0);
            libc::cfmakeraw(&mut t);
            assert_eq!(libc::tcsetattr(program, libc::TCSANOW, &t), 0);
        }
        // SAFETY: each descriptor is open and owned by nothing else.
        unsafe { (File::from_raw_fd(terminal), File::from_raw_fd(program)) }
    }

    #[cfg(unix)]
    fn answer(mut terminal: File, reply: Option<&'static [u8]>) -> std::thread::JoinHandle<File> {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut seen = Vec::new();
            let mut buf = [0u8; 64];
            while !seen.ends_with(BACKGROUND_QUERY) {
                let n = terminal.read(&mut buf).unwrap();
                seen.extend_from_slice(&buf[..n]);
            }
            if let Some(reply) = reply {
                terminal.write_all(reply).unwrap();
            }
            terminal
        })
    }

    #[cfg(unix)]
    #[test]
    fn a_terminal_that_answers_gives_its_appearance() {
        for (reply, want) in [
            (
                &b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\\x1b[?62;22c"[..],
                Some(Appearance::Dark),
            ),
            (
                &b"\x1b]11;rgb:ffff/ffff/ffff\x07\x1b[?62;22c"[..],
                Some(Appearance::Light),
            ),
            // No OSC 11, only DA1: no colour, and no waiting out the timeout.
            (&b"\x1b[?62;22c"[..], None),
        ] {
            let (terminal, program) = pty();
            let side = answer(terminal, Some(reply));
            let started = std::time::Instant::now();
            assert_eq!(detect_background(&program, Duration::from_secs(5)), want);
            assert!(started.elapsed() < Duration::from_secs(2));
            side.join().unwrap();
        }
    }

    // A terminal over a slow link answers after the first frame would have
    // been drawn: the reply is still read whole, and nothing is left in the
    // tty for crossterm to take as keys.
    #[cfg(unix)]
    #[test]
    fn a_late_reply_is_read_and_nothing_is_left_behind() {
        use std::os::fd::AsRawFd;
        let (mut terminal, program) = pty();
        let side = std::thread::spawn(move || {
            use std::io::Read;
            let mut seen = Vec::new();
            let mut buf = [0u8; 64];
            while !seen.ends_with(BACKGROUND_QUERY) {
                let n = terminal.read(&mut buf).unwrap();
                seen.extend_from_slice(&buf[..n]);
            }
            std::thread::sleep(Duration::from_millis(400));
            terminal
                .write_all(b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\\x1b[?62;22c")
                .unwrap();
            terminal
        });
        assert_eq!(
            detect_background(&program, BACKGROUND_TIMEOUT),
            Some(Appearance::Dark)
        );
        let _terminal = side.join().unwrap();
        let mut fd = libc::pollfd {
            fd: program.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one live pollfd, count one.
        let ready = unsafe { libc::poll(&mut fd, 1, 50) };
        assert_eq!(ready, 0, "bytes left in the tty");
    }

    #[cfg(unix)]
    #[test]
    fn a_silent_terminal_times_out() {
        let (terminal, program) = pty();
        let side = answer(terminal, None);
        let started = std::time::Instant::now();
        assert_eq!(detect_background(&program, BACKGROUND_TIMEOUT), None);
        let waited = started.elapsed();
        assert!(waited >= BACKGROUND_TIMEOUT, "{waited:?}");
        assert!(waited < BACKGROUND_TIMEOUT * 4, "{waited:?}");
        side.join().unwrap();

        // An OSC 11 reply without the DA1 one: kept, after the timeout.
        let (terminal, program) = pty();
        let side = answer(terminal, Some(b"\x1b]11;rgb:ffff/ffff/ffff\x07"));
        assert_eq!(
            detect_background(&program, BACKGROUND_TIMEOUT),
            Some(Appearance::Light)
        );
        side.join().unwrap();
    }
}
