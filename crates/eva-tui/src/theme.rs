//! What each part of the screen means, and the colours that say so.
//!
//! The code names a [`Role`], never a colour. A theme gives each role its colour. Normal text
//! always keeps the colour of the terminal, and the background of the window is never touched.

/// What a piece of text is, not how it looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    Text,
    /// The person's own message, headings, keys.
    Strong,
    /// A selection in the draft uses the terminal’s reverse video.
    Selected,
    /// Times, hints, the status line.
    Dim,
    /// The empty part of a bar, the dot between facts. Never for words.
    Faint,
    /// The dot, the bar, the chosen row, links.
    Accent,
    Ok,
    /// Needs the person, or is nearly full.
    Warn,
    Bad,
    Code,
    Add,
    Del,
    /// First and second level headings, table headers (bold C3, shares `warn`).
    Heading,
    /// Third level headings and code functions (C6).
    Subheading,
    /// Bold words in an answer (C4).
    Bold,
    /// Words of a programming language in a code block.
    Keyword,
    /// Numbers in a code block.
    Number,
    /// Five bold colour stops (`0` to `4`) for a recognised word (`ultrathink`), or `0` alone.
    Sweep(u8),
    /// Bold colour for a helper's name, cycling C2, C3, C4, C6 by launch order.
    Helper(u8),
}

/// The stops of [`Role::Sweep`], from the first letters to the last.
fn sweep(n: u8) -> Role {
    match n {
        0 => Role::Subheading,
        1 => Role::Accent,
        2 => Role::Code,
        3 => Role::Bold,
        _ => Role::Keyword,
    }
}

/// Red, green and blue, and the nearest of the 256 colours a terminal has by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colour {
    True { rgb: (u8, u8, u8), near: u8 },
    /// One of the terminal's own colours, 0 to 255.
    Own(u8),
}

impl Colour {
    /// `#rrggbb`, or a number of the terminal's palette.
    pub fn parse(text: &str) -> Option<Self> {
        if let Ok(number) = text.parse::<u8>() {
            return Some(Self::Own(number));
        }
        let hex = text.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let part = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
        let rgb = (part(0)?, part(2)?, part(4)?);
        Some(Self::True { rgb, near: nearest(rgb) })
    }

    pub(crate) fn front(self, all: bool) -> String {
        match self {
            Self::True { rgb: (r, g, b), .. } if all => format!("38;2;{r};{g};{b}"),
            Self::True { near, .. } => format!("38;5;{near}"),
            Self::Own(n) if n < 8 => format!("3{n}"),
            Self::Own(n) => format!("38;5;{n}"),
        }
    }

    pub(crate) fn back(self) -> String {
        match self {
            Self::True { rgb: (r, g, b), .. } => format!("48;2;{r};{g};{b}"),
            Self::Own(n) => format!("48;5;{n}"),
        }
    }
}

/// The nearest colour of the 6 x 6 x 6 cube and the greys.
fn nearest(rgb: (u8, u8, u8)) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let far = |a: u8, b: u8| u32::from(a.abs_diff(b)).pow(2);
    let near = |v: u8| (0..6u8).min_by_key(|i| far(STEPS[usize::from(*i)], v)).unwrap_or(0);
    let (r, g, b) = (near(rgb.0), near(rgb.1), near(rgb.2));
    let away = |c: (u8, u8, u8)| far(c.0, rgb.0) + far(c.1, rgb.1) + far(c.2, rgb.2);
    let cube = away((STEPS[usize::from(r)], STEPS[usize::from(g)], STEPS[usize::from(b)]));
    let grey = (0..24u8).min_by_key(|i| away((8 + i * 10, 8 + i * 10, 8 + i * 10))).unwrap_or(0);
    let level = 8 + grey * 10;
    if away((level, level, level)) < cube { 232 + grey } else { 16 + 36 * r + 6 * g + b }
}

const fn rgb(hex: u32, near: u8) -> Colour {
    Colour::True { rgb: ((hex >> 16) as u8, (hex >> 8) as u8, hex as u8), near }
}

/// A colour for each role. `None` keeps the colour of the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub name: String,
    pub dark: bool,
    pub accent: Colour,
    pub ok: Colour,
    pub warn: Colour,
    pub bad: Colour,
    pub code: Colour,
    /// `None` uses the terminal's own way to write faint text.
    pub dim: Option<Colour>,
    pub faint: Option<Colour>,
    pub add: Colour,
    pub del: Colour,
    /// Behind added and removed lines. Only drawn with 24-bit colour.
    pub add_back: Option<Colour>,
    pub del_back: Option<Colour>,
    pub subheading: Colour,
    /// `None` keeps the terminal's own bold foreground.
    pub bold: Option<Colour>,
    pub keyword: Colour,
    pub number: Colour,
}

/// The themes that come with Eva, as a person names them. `strong` has a second set for light
/// windows.
pub const THEMES: [&str; 5] = ["night", "paper", "ember", "strong", "terminal"];
/// The names a theme file may give a colour to.
pub const COLOUR_NAMES: [&str; 15] = [
    "accent", "ok", "warn", "bad", "code", "dim", "faint", "add", "del", "add_back", "del_back",
    "subheading", "bold", "keyword", "number",
];

impl Theme {
    /// The terminal's own 16 colours.
    pub fn terminal() -> Self {
        Self {
            name: "terminal".into(),
            dark: true,
            accent: Colour::Own(6),
            ok: Colour::Own(2),
            warn: Colour::Own(3),
            bad: Colour::Own(1),
            code: Colour::Own(5),
            dim: None,
            faint: None,
            add: Colour::Own(2),
            del: Colour::Own(1),
            add_back: None,
            del_back: None,
            subheading: Colour::Own(4),
            bold: None,
            keyword: Colour::Own(5),
            number: Colour::Own(3),
        }
    }

    /// One of [`THEMES`]. `dark` chooses between the two sets of `strong`.
    pub fn built_in(name: &str, dark: bool) -> Option<Self> {
        // accent (C1), ok (C2), warn (C3), bad (C5), code, dim (Muted), faint (Rule), add_back, del_back
        // prose: subheading (C6), bold (C4), keyword, number
        let (dark, set, prose) = match (name, dark) {
            ("terminal", _) => return Some(Self { dark, ..Self::terminal() }),
            ("night", _) => (
                true,
                [(0x38BDF8, 75), (0x7FD6A2, 78), (0xF6C766, 221), (0xFF938B, 210), (0xB8C7FF, 147), (0xA2AEBA, 248), (0x708090, 244), (0x12301F, 0), (0x3A1A1C, 0)],
                [(0x6DD9D5, 80), (0xDAB3FF, 183), (0xF69BC4, 211), (0xFFB580, 215)],
            ),
            ("paper", _) => (
                false,
                [(0x005FAB, 25), (0x17663B, 22), (0x805300, 94), (0xA32B36, 124), (0x4A459D, 61), (0x55616C, 241), (0x818C96, 244), (0xDDF3E4, 15), (0xFBE3E1, 15)],
                [(0x006566, 23), (0x733699, 90), (0x9A275D, 125), (0x914100, 88)],
            ),
            ("ember", _) => (
                true,
                [(0xFFB26B, 215), (0xA9D18E, 150), (0xFFD866, 221), (0xFF8F7A, 210), (0xE6C9A8, 187), (0xB3A698, 248), (0x776B60, 242), (0x24301C, 0), (0x3D1F1A, 0)],
                [(0x82D1CC, 116), (0xE0B8E8, 183), (0xE8A0BF, 181), (0xFFD866, 221)],
            ),
            ("strong", true) => (
                true,
                [(0x6FD0FF, 81), (0x8CF0B0, 121), (0xFFD84D, 221), (0xFFA39C, 217), (0xC9D4FF, 189), (0xD0D7DE, 188), (0x97A3AE, 247), (0x0E3A20, 0), (0x4A1518, 0)],
                [(0x7CECE6, 80), (0xE6C6FF, 183), (0xFFB3D9, 218), (0xFFC880, 216)],
            ),
            ("strong", false) => (
                false,
                [(0x004A99, 24), (0x0B5A2B, 22), (0x6B4300, 58), (0x8F1010, 88), (0x33268F, 54), (0x30383F, 237), (0x66717B, 242), (0xD5F2DE, 15), (0xFBDAD7, 15)],
                [(0x005254, 23), (0x5E1B80, 54), (0x82124A, 89), (0x753000, 52)],
            ),
            _ => return None,
        };
        let [accent, ok, warn, bad, code, dim, faint, add_back, del_back] = set.map(|(hex, near)| rgb(hex, near));
        let [subheading, bold, keyword, number] = prose.map(|(hex, near)| rgb(hex, near));
        Some(Self {
            name: name.into(),
            dark,
            accent,
            ok,
            warn,
            bad,
            code,
            dim: Some(dim),
            faint: Some(faint),
            add: ok,
            del: bad,
            add_back: Some(add_back),
            del_back: Some(del_back),
            subheading,
            bold: Some(bold),
            keyword,
            number,
        })
    }

    /// Give one of [`COLOUR_NAMES`] another colour. `false` when there is no such name.
    pub fn set(&mut self, name: &str, colour: Colour) -> bool {
        match name {
            "accent" => self.accent = colour,
            "ok" => self.ok = colour,
            "warn" => self.warn = colour,
            "bad" => self.bad = colour,
            "code" => self.code = colour,
            "dim" => self.dim = Some(colour),
            "faint" => self.faint = Some(colour),
            "add" => self.add = colour,
            "del" => self.del = colour,
            "add_back" => self.add_back = Some(colour),
            "del_back" => self.del_back = Some(colour),
            "subheading" => self.subheading = colour,
            "bold" => self.bold = Some(colour),
            "keyword" => self.keyword = colour,
            "number" => self.number = colour,
            _ => return false,
        }
        true
    }

    /// The theme that fits a window whose background is dark, light or not known.
    pub fn fitting(dark: Option<bool>) -> Self {
        let name = match dark {
            Some(true) => "night",
            Some(false) => "paper",
            None => "terminal",
        };
        Self::built_in(name, dark != Some(false)).unwrap_or_else(Self::terminal)
    }

    pub(crate) fn colour(&self, role: Role) -> Option<Colour> {
        match role {
            Role::Text | Role::Strong | Role::Selected => None,
            Role::Dim => self.dim,
            Role::Faint => self.faint,
            Role::Accent => Some(self.accent),
            Role::Ok => Some(self.ok),
            Role::Warn | Role::Heading => Some(self.warn),
            Role::Bad => Some(self.bad),
            Role::Code => Some(self.code),
            Role::Add => Some(self.add),
            Role::Del => Some(self.del),
            Role::Subheading => Some(self.subheading),
            Role::Bold => self.bold,
            Role::Keyword => Some(self.keyword),
            Role::Number => Some(self.number),
            Role::Helper(at) => match at % 4 {
                0 => Some(self.ok),
                1 => Some(self.warn),
                2 => self.bold.or(Some(self.keyword)),
                _ => Some(self.subheading),
            },
            Role::Sweep(n) => self.colour(sweep(n)).or(Some(self.code)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_can_be_read_on_its_background() {
        let light = |c: Colour| {
            let Colour::True { rgb: (r, g, b), .. } = c else { panic!("a colour of the terminal") };
            let part = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * part(r) + 0.7152 * part(g) + 0.0722 * part(b)
        };
        let contrast = |a: Colour, b: Colour| {
            let (a, b) = (light(a), light(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for (name, dark, least) in [("night", true, 4.5), ("paper", false, 4.5), ("ember", true, 4.5), ("strong", true, 7.0), ("strong", false, 7.0)] {
            let theme = Theme::built_in(name, dark).unwrap();
            assert_eq!(theme.dark, dark);
            let grounds: &[u32] = if dark { &[0x000000, 0x0B0F14, 0x1E1E1E, 0x282C34] } else { &[0xFFFFFF, 0xF4F6F8, 0xFDF6E3] };
            for role in [
                Role::Accent, Role::Ok, Role::Warn, Role::Bad, Role::Code, Role::Dim, Role::Add, Role::Del,
                Role::Heading, Role::Subheading, Role::Bold, Role::Keyword, Role::Number,
            ] {
                for ground in grounds {
                    let is = contrast(theme.colour(role).unwrap(), rgb(*ground, 0));
                    assert!(is >= least, "{name} {role:?} on {ground:06x}: {is:.2}");
                }
            }
            for (role, back) in [(Role::Add, theme.add_back), (Role::Del, theme.del_back)] {
                assert!(contrast(theme.colour(role).unwrap(), back.unwrap()) >= 4.5, "{name} {role:?} on its own background");
            }
            for step in 0..5u8 {
                for ground in grounds {
                    let is = contrast(theme.colour(Role::Sweep(step)).unwrap(), rgb(*ground, 0));
                    assert!(is >= least, "{name} Sweep({step}) on {ground:06x}: {is:.2}");
                }
            }
        }
    }

    #[test]
    fn a_colour_is_six_digits_or_a_number() {
        assert_eq!(Colour::parse("214"), Some(Colour::Own(214)));
        let Some(Colour::True { rgb, near }) = Colour::parse("#7AA2F7") else { panic!() };
        assert_eq!((rgb, near), ((0x7A, 0xA2, 0xF7), 111));
        assert_eq!(Colour::parse("#808080").map(|c| c.front(false)), Some("38;5;244".into()));
        for wrong in ["", "#12345", "#12345g", "red", "256", "-1", "#1234567", "#ééé"] {
            assert_eq!(Colour::parse(wrong), None, "{wrong}");
        }
        assert!(THEMES.iter().all(|name| Theme::built_in(name, true).is_some()));
        assert!(Theme::built_in("harbour", true).is_none());
        let mut own = Theme::terminal();
        assert!(COLOUR_NAMES.iter().all(|name| own.set(name, Colour::Own(1))) && !own.set("text", Colour::Own(1)));
    }

    #[test]
    fn the_background_chooses_the_theme() {
        assert_eq!(Theme::fitting(Some(true)).name, "night");
        assert_eq!(Theme::fitting(Some(false)).name, "paper");
        assert_eq!(Theme::fitting(None), Theme::terminal());
    }

    #[test]
    fn night_and_paper_match_design_sheet_and_every_theme_keeps_six_c_colours_distinct() {
        let night = Theme::built_in("night", true).unwrap();
        assert_eq!(night.accent, rgb(0x38BDF8, 75));
        assert_eq!(night.ok, rgb(0x7FD6A2, 78));
        assert_eq!(night.warn, rgb(0xF6C766, 221));
        assert_eq!(night.colour(Role::Heading), Some(night.warn));
        assert_eq!(night.bold, Some(rgb(0xDAB3FF, 183)));
        assert_eq!(night.bad, rgb(0xFF938B, 210));
        assert_eq!(night.subheading, rgb(0x6DD9D5, 80));
        assert_eq!(night.code, rgb(0xB8C7FF, 147));
        assert_eq!(night.keyword, rgb(0xF69BC4, 211));
        assert_eq!(night.number, rgb(0xFFB580, 215));
        assert_eq!(night.dim, Some(rgb(0xA2AEBA, 248)));
        assert_eq!(night.faint, Some(rgb(0x708090, 244)));

        let paper = Theme::built_in("paper", false).unwrap();
        assert_eq!(paper.accent, rgb(0x005FAB, 25));
        assert_eq!(paper.ok, rgb(0x17663B, 22));
        assert_eq!(paper.warn, rgb(0x805300, 94));
        assert_eq!(paper.colour(Role::Heading), Some(paper.warn));
        assert_eq!(paper.bold, Some(rgb(0x733699, 90)));
        assert_eq!(paper.bad, rgb(0xA32B36, 124));
        assert_eq!(paper.subheading, rgb(0x006566, 23));
        assert_eq!(paper.code, rgb(0x4A459D, 61));
        assert_eq!(paper.keyword, rgb(0x9A275D, 125));
        assert_eq!(paper.number, rgb(0x914100, 88));
        assert_eq!(paper.dim, Some(rgb(0x55616C, 241)));
        assert_eq!(paper.faint, Some(rgb(0x818C96, 244)));

        for (name, dark) in [("night", true), ("paper", false), ("ember", true), ("strong", true), ("strong", false), ("terminal", true)] {
            let theme = Theme::built_in(name, dark).unwrap();
            let c6 = [
                theme.colour(Role::Accent),
                theme.colour(Role::Ok),
                theme.colour(Role::Warn),
                theme.colour(Role::Bold),
                theme.colour(Role::Bad),
                theme.colour(Role::Subheading),
            ];
            for i in 0..c6.len() {
                for j in i + 1..c6.len() {
                    assert_ne!(c6[i], c6[j], "{name}({dark}) C{} and C{} collide", i + 1, j + 1);
                    if let (Some(Colour::True { near: a, .. }), Some(Colour::True { near: b, .. })) = (c6[i], c6[j]) {
                        assert_ne!(a, b, "{name}({dark}) 256-colour C{} ({a}) and C{} ({b}) collide", i + 1, j + 1);
                    }
                }
            }
        }
    }
}
