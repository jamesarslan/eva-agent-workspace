//! How roles are written to this terminal: with which theme, how many colours and which signs.

use crate::signs::Signs;
use crate::theme::{Role, Theme};
use std::sync::OnceLock;

/// How many colours a terminal has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Depth {
    /// Nothing is written but the text itself: a pipe, a file, a test.
    #[default]
    Plain,
    /// `NO_COLOR`: bold and faint text, and no colour.
    None,
    /// The terminal's own 16 colours.
    Basic,
    /// 256 colours.
    Palette,
    /// 24-bit colour.
    True,
}

/// Writes text in the look of its role, or leaves it alone.
#[derive(Clone, Copy, Debug)]
pub struct Paint {
    theme: Option<&'static Theme>,
    depth: Depth,
    signs: Signs,
    links: bool,
    /// Writes internal role tags (`\x1b[?<id>~`) instead of SGR codes, for turning rendered text into [`Line`]s.
    tagged: bool,
}

impl PartialEq for Paint {
    fn eq(&self, other: &Self) -> bool {
        (self.depth, self.signs, self.links, self.tagged) == (other.depth, other.signs, other.links, other.tagged) && self.theme == other.theme
    }
}

fn terminal() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(Theme::terminal)
}

impl Paint {
    /// For tests, pipes and files: no code of any kind.
    pub const PLAIN: Self = Self { theme: None, depth: Depth::Plain, signs: Signs::Full, links: false, tagged: false };

    pub fn new(theme: &'static Theme, depth: Depth, signs: Signs) -> Self {
        Self { theme: Some(theme), depth, signs, links: false, tagged: false }
    }

    /// Writes private role marks so [`crate::markdown_lines`] can rebuild [`crate::Line`]s without losing roles.
    pub(crate) fn tagged() -> Self {
        Self { theme: None, depth: Depth::Basic, signs: Signs::Full, links: false, tagged: true }
    }

    pub(crate) fn is_tagged(self) -> bool {
        self.tagged
    }

    /// Whether links can be clicked (OSC 8) in this terminal.
    pub fn with_links(mut self, links: bool) -> Self {
        self.links = links && self.depth != Depth::Plain;
        self
    }

    pub fn links(self) -> bool {
        self.links && self.depth != Depth::Plain
    }

    /// The terminal's own colours, which are always there. `colour` says whether any are wanted.
    pub fn basic(colour: bool) -> Self {
        if colour { Self::new(terminal(), Depth::Basic, Signs::Full) } else { Self::PLAIN }
    }

    /// For output of a command that asks the terminal nothing: colours when `at_terminal`.
    pub fn simple(at_terminal: bool) -> Self {
        let lookup = |name: &str| std::env::var(name).ok();
        if !at_terminal || !fancy_terminal() {
            return Self { signs: Signs::Full, ..Self::PLAIN };
        }
        let depth = if no_colour(lookup) { Depth::None } else { Depth::Basic };
        Self::new(terminal(), depth, Signs::known(lookup)).with_links(supports_links(lookup))
    }

    pub fn theme(self) -> &'static Theme {
        self.theme.unwrap_or_else(terminal)
    }

    pub fn depth(self) -> Depth {
        self.depth
    }

    pub fn signs(self) -> Signs {
        self.signs
    }

    /// `text` in the look of `role`, with its signs.
    pub fn role(self, role: Role, text: &str) -> String {
        if self.tagged {
            return tag_role(role, text);
        }
        let text = self.signs.write(text);
        match self.code(role) {
            Some(code) if !text.is_empty() => format!("\x1b[{code}m{text}\x1b[0m"),
            _ => text,
        }
    }

    /// `text` in the look of `role`, optionally set bold.
    pub fn role_bold(self, role: Role, bold: bool, text: &str) -> String {
        if !bold {
            return self.role(role, text);
        }
        let text = self.signs.write(text);
        if self.depth == Depth::Plain || text.is_empty() {
            return text;
        }
        let code = match self.code(role) {
            Some(c) if c == "1" || c.starts_with("1;") => c,
            Some(c) => format!("1;{c}"),
            None => "1".into(),
        };
        format!("\x1b[{code}m{text}\x1b[0m")
    }

    /// The numbers of the terminal's style for a role.
    pub(crate) fn code(self, role: Role) -> Option<String> {
        if self.depth == Depth::Plain || role == Role::Text {
            return None;
        }
        if role == Role::Selected {
            return Some("7".into());
        }
        if role == Role::Strong {
            return Some("1".into());
        }
        let bold = matches!(role, Role::Heading | Role::Subheading | Role::Bold | Role::Sweep(_) | Role::Helper(_));
        let dim = matches!(role, Role::Dim | Role::Faint);
        if self.depth == Depth::None {
            return if bold { Some("1".into()) } else if dim { Some("2".into()) } else { None };
        }
        let theme = if self.depth == Depth::Basic { terminal() } else { self.theme() };
        let Some(colour) = theme.colour(role) else {
            return if bold { Some("1".into()) } else if dim { Some("2".into()) } else { None };
        };
        let front = colour.front(self.depth == Depth::True);
        let front = if bold { format!("1;{front}") } else { front };
        let back = match role {
            Role::Add => theme.add_back,
            Role::Del => theme.del_back,
            _ => None,
        };
        Some(match back.filter(|_| self.depth == Depth::True) {
            Some(back) => format!("{front};{}", back.back()),
            None => front,
        })
    }

    /// Foreground SGR code for `role` alone (no weight), or `None` when uncoloured.
    pub(crate) fn front_code(self, role: Role) -> Option<String> {
        if matches!(self.depth, Depth::Plain | Depth::None) {
            return None;
        }
        let theme = if self.depth == Depth::Basic { terminal() } else { self.theme() };
        theme.colour(role).map(|c| c.front(self.depth == Depth::True))
    }

    /// Wrap `text` with explicit SGR attributes (such as `"1;4"` or `"3"`) plus an optional role colour.
    pub(crate) fn styled(self, attrs: &str, role: Role, text: &str) -> String {
        if self.tagged {
            let role = if role == Role::Text && attrs.split(';').any(|a| a == "1") {
                Role::Strong
            } else if role == Role::Text && attrs.split(';').any(|a| a == "2") {
                Role::Dim
            } else {
                role
            };
            return tag_role(role, text);
        }
        let text = self.signs.write(text);
        if self.depth == Depth::Plain || text.is_empty() {
            return text;
        }
        let colour = self.front_code(role);
        let dim = matches!(role, Role::Dim | Role::Faint) && colour.is_none();
        let mut codes = String::new();
        if !attrs.is_empty() {
            codes.push_str(attrs);
        }
        if dim {
            if !codes.is_empty() {
                codes.push(';');
            }
            codes.push('2');
        } else if let Some(fg) = colour {
            if !codes.is_empty() {
                codes.push(';');
            }
            codes.push_str(&fg);
        }
        if codes.is_empty() { text } else { format!("\x1b[{codes}m{text}\x1b[0m") }
    }

    /// Underlined accent text, wrapped in an OSC 8 hyperlink when the terminal supports it.
    pub(crate) fn link(self, text: &str, url: Option<&str>) -> String {
        let styled = self.styled("4", Role::Accent, text);
        if styled.is_empty() || !self.links() {
            return styled;
        }
        let Some(url) = url.filter(|u| is_clickable_url(u)) else {
            return styled;
        };
        format!("\x1b]8;;{url}\x1b\\{styled}\x1b]8;;\x1b\\")
    }

    pub fn dim(self, text: &str) -> String {
        self.role(Role::Dim, text)
    }
    pub fn bold(self, text: &str) -> String {
        self.role(Role::Strong, text)
    }
    pub fn italic(self, text: &str) -> String {
        if self.tagged {
            return text.to_string();
        }
        let text = self.signs.write(text);
        if self.depth == Depth::Plain || text.is_empty() { text } else { format!("\x1b[3m{text}\x1b[0m") }
    }
    pub fn ok(self, text: &str) -> String {
        self.role(Role::Ok, text)
    }
    pub fn warn(self, text: &str) -> String {
        self.role(Role::Warn, text)
    }
    pub fn bad(self, text: &str) -> String {
        self.role(Role::Bad, text)
    }
    pub fn accent(self, text: &str) -> String {
        self.role(Role::Accent, text)
    }
    pub fn code_text(self, text: &str) -> String {
        self.role(Role::Code, text)
    }
    pub fn heading(self, text: &str) -> String {
        self.role(Role::Heading, text)
    }
    pub fn subheading(self, text: &str) -> String {
        self.role(Role::Subheading, text)
    }
}

const ROLE_ORDER: [Role; 16] = [
    Role::Text, Role::Strong, Role::Dim, Role::Faint, Role::Accent, Role::Ok, Role::Warn, Role::Bad, Role::Code,
    Role::Add, Role::Del, Role::Heading, Role::Subheading, Role::Bold, Role::Keyword, Role::Number,
];

fn tag_role(role: Role, text: &str) -> String {
    if text.is_empty() || role == Role::Text {
        return text.to_string();
    }
    let id = ROLE_ORDER.iter().position(|r| *r == role).unwrap_or(0);
    if id == 0 { text.to_string() } else { format!("\x1b[?{id}~{text}\x1b[?0~") }
}

pub(crate) fn role_from_tag(id: usize) -> Role {
    ROLE_ORDER.get(id).copied().unwrap_or(Role::Text)
}

/// Whether `url` is safe to place inside an OSC 8 terminal hyperlink (safe scheme, no control or
/// whitespace characters, no embedded credentials, and no pairing fragment).
pub fn is_clickable_url(url: &str) -> bool {
    let ok_scheme = if let Some(rest) = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")) {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        !authority.is_empty() && !authority.contains('@') && !url.contains("#pair=")
    } else {
        url.starts_with("mailto:")
    };
    ok_scheme
        && !url.bytes().any(|b| b <= b' ' || b == 0x7f)
        && !url.chars().any(char::is_control)
        && crate::text::clean(url) == url
}

/// Whether the environment names a terminal known to support OSC 8 clickable links.
pub fn supports_links(lookup: impl Fn(&str) -> Option<String>) -> bool {
    let term = lookup("TERM").unwrap_or_default().to_lowercase();
    if term == "dumb" || term == "linux" {
        return false;
    }
    if lookup("TMUX").is_some() || lookup("STY").is_some() {
        return false;
    }
    if lookup("WT_SESSION").is_some()
        || lookup("KITTY_WINDOW_ID").is_some()
        || lookup("KONSOLE_VERSION").is_some()
        || lookup("DOMTERM").is_some()
    {
        return true;
    }
    if term.is_empty() && !cfg!(windows) {
        return false;
    }
    if term == "xterm-kitty" || term.starts_with("foot") {
        return true;
    }
    if lookup("VTE_VERSION").and_then(|v| v.parse::<u32>().ok()).is_some_and(|v| v >= 5000) {
        return true;
    }
    let program = lookup("TERM_PROGRAM").unwrap_or_default().to_lowercase();
    matches!(
        program.as_str(),
        "iterm.app" | "wezterm" | "ghostty" | "vscode" | "hyper" | "tabby" | "rio" | "warpterminal" | "alacritty" | "mintty" | "contour"
    )
}

/// How many colours the words of the environment promise.
pub fn depth(lookup: impl Fn(&str) -> Option<String>) -> Depth {
    let has = |name: &str| lookup(name).is_some();
    let is = |name: &str, one_of: &[&str]| lookup(name).is_some_and(|v| one_of.contains(&v.to_lowercase().as_str()));
    if is("TERM", &["dumb"]) {
        // It would write the codes as letters.
        Depth::Plain
    } else if no_colour(&lookup) {
        Depth::None
    } else if is("COLORTERM", &["truecolor", "24bit"]) || has("WT_SESSION") {
        Depth::True
    } else if lookup("TERM").is_some_and(|term| term.contains("256color")) {
        Depth::Palette
    } else {
        Depth::Basic
    }
}

/// The rule of no-color.org: set, and not empty.
pub(crate) fn no_colour(lookup: impl Fn(&str) -> Option<String>) -> bool {
    lookup("NO_COLOR").is_some_and(|v| !v.is_empty())
}

/// Colour needs a terminal that can show it, and a person who has not turned it off.
pub fn colour_on(terminal: bool) -> bool {
    terminal && !no_colour(|name| std::env::var(name).ok()) && fancy_terminal()
}

/// A terminal that understands cursor movement. `TERM=dumb` says it does not.
pub fn fancy_terminal() -> bool {
    std::env::var("TERM").map_or(cfg!(windows), |term| !term.is_empty() && term != "dumb")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_is_written_with_as_many_colours_as_there_are() {
        let night: &'static Theme = Box::leak(Box::new(Theme::fitting(Some(true))));
        let look = |depth| {
            let paint = Paint::new(night, depth, Signs::Full);
            [Role::Text, Role::Strong, Role::Dim, Role::Accent, Role::Add].map(|r| paint.role(r, "a"))
        };
        assert_eq!(look(Depth::True), ["a", "\x1b[1ma\x1b[0m", "\x1b[38;2;162;174;186ma\x1b[0m", "\x1b[38;2;56;189;248ma\x1b[0m", "\x1b[38;2;127;214;162;48;2;18;48;31ma\x1b[0m"]);
        assert_eq!(look(Depth::Palette), ["a", "\x1b[1ma\x1b[0m", "\x1b[38;5;248ma\x1b[0m", "\x1b[38;5;75ma\x1b[0m", "\x1b[38;5;78ma\x1b[0m"]);
        assert_eq!(look(Depth::Basic), ["a", "\x1b[1ma\x1b[0m", "\x1b[2ma\x1b[0m", "\x1b[36ma\x1b[0m", "\x1b[32ma\x1b[0m"]);
        assert_eq!(look(Depth::None), ["a", "\x1b[1ma\x1b[0m", "\x1b[2ma\x1b[0m", "a", "a"], "without colour the bold and faint words stay");
        assert_eq!(look(Depth::Plain), ["a"; 5]);
        // Sweep is bold across True, 256, 16 and NO_COLOR, and plain text in Plain.
        assert!(Paint::new(night, Depth::True, Signs::Full).role(Role::Sweep(2), "at").starts_with("\x1b[1;38;2;"));
        assert!(Paint::new(night, Depth::Palette, Signs::Full).role(Role::Sweep(2), "at").starts_with("\x1b[1;38;5;"));
        assert_eq!(Paint::new(night, Depth::Basic, Signs::Full).role(Role::Sweep(0), "ul"), "\x1b[1;34mul\x1b[0m");
        assert_eq!(Paint::new(night, Depth::None, Signs::Full).role(Role::Sweep(2), "at"), "\x1b[1mat\x1b[0m");
        assert_eq!(Paint::PLAIN.role(Role::Sweep(2), "at"), "at");
    }

    #[test]
    fn the_environment_says_how_many_colours_there_are() {
        let with = |pairs: &'static [(&'static str, &'static str)]| {
            depth(move |name| pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()))
        };
        assert_eq!(with(&[("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]), Depth::True);
        assert_eq!(with(&[("TERM", "screen-256color")]), Depth::Palette);
        assert_eq!(with(&[("TERM", "xterm")]), Depth::Basic);
        assert_eq!(with(&[("WT_SESSION", "1")]), Depth::True);
        assert_eq!(with(&[("TERM", "dumb"), ("COLORTERM", "truecolor")]), Depth::Plain);
        assert_eq!(with(&[("COLORTERM", "truecolor"), ("NO_COLOR", "1")]), Depth::None);
        assert_eq!(with(&[("COLORTERM", "truecolor"), ("NO_COLOR", "")]), Depth::True, "empty is not set");
    }

    #[test]
    fn new_roles_and_osc8_links_follow_terminal_capabilities() {
        static NIGHT: std::sync::LazyLock<Theme> = std::sync::LazyLock::new(|| Theme::built_in("night", true).unwrap());
        let rich = Paint::new(&NIGHT, Depth::True, Signs::Full).with_links(true);
        assert!(rich.role(Role::Heading, "H").starts_with("\x1b[1;38;2;"));
        assert!(rich.role(Role::Subheading, "S").starts_with("\x1b[1;38;2;"));
        assert!(rich.role(Role::Bold, "B").starts_with("\x1b[1;38;2;"));
        assert!(rich.link("docs", Some("https://example.com")).starts_with("\x1b]8;;https://example.com\x1b\\"));

        let no_color = Paint::new(&NIGHT, Depth::None, Signs::Full);
        assert_eq!(no_color.role(Role::Heading, "H"), "\x1b[1mH\x1b[0m");
        assert_eq!(no_color.role(Role::Bold, "B"), "\x1b[1mB\x1b[0m");
        assert_eq!(no_color.role(Role::Dim, "C"), "\x1b[2mC\x1b[0m");
        assert_eq!(no_color.role(Role::Keyword, "fn"), "fn");
        assert_eq!(no_color.link("docs", Some("https://example.com")), "\x1b[4mdocs\x1b[0m");

        let by = |pairs: &'static [(&'static str, &'static str)]| {
            supports_links(move |name| pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()))
        };
        assert!(by(&[("TERM", "xterm-256color"), ("TERM_PROGRAM", "ghostty")]));
        assert!(by(&[("TERM", "xterm-kitty")]));
        assert!(by(&[("WT_SESSION", "1")]));
        assert!(!by(&[("TERM", "xterm-256color"), ("TERM_PROGRAM", "Apple_Terminal")]));
        assert!(!by(&[("TERM", "tmux-256color"), ("TMUX", "/tmp/tmux"), ("TERM_PROGRAM", "ghostty")]));
        assert!(!by(&[("TERM", "dumb"), ("TERM_PROGRAM", "ghostty")]));
    }

    #[test]
    fn clickable_url_rejects_unsafe_schemes_controls_credentials_and_pair_fragments() {
        assert!(is_clickable_url("https://auth.example.com/oauth/authorize?state=demo&code_challenge=abc"));
        assert!(is_clickable_url("http://127.0.0.1:4310/api/accounts/authorize?state=demo"));
        assert!(is_clickable_url("mailto:person@example.com"));

        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://",
            "https:///path",
            "https://user:secret@auth.example.com/oauth/authorize",
            "http://127.0.0.1:4310/app/#pair=0123",
            "https://auth.example.com/oauth?state=demo with space",
            "https://auth.example.com/oauth?state=demo\nnext",
            "https://auth.example.com/oauth?state=demo\x1b]52;c;ZGF0YQ==\x07",
            "https://auth.example.com/oauth?state=demo\u{009c}injected",
            "https://auth.example.com/oauth?state=demo\u{202e}spoof",
            "https://auth.example.com/oauth?state=demo\x7f",
        ] {
            assert!(!is_clickable_url(bad), "should reject {bad:?}");
        }
    }
}
