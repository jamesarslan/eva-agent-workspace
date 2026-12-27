//! The few signs Eva writes, and what stands for them where only plain letters can be shown.

/// Which signs a terminal can show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Signs {
    #[default]
    Full,
    /// Without UTF-8, or because the person wants it.
    Ascii,
}

/// Eva at work.
pub const DOT: &str = "●";
/// The end of a turn.
pub const END: &str = "▪";
/// Not begun, waiting, nothing heard.
pub const OPEN: &str = "○";
pub const DONE: &str = "✓";
pub const FAILED: &str = "×";
/// Refused or stopped.
pub const STOPPED: &str = "–";
/// The input, the person's message, the chosen row.
pub const MARK: &str = "›";
/// Something waits for an answer.
pub const ASKS: &str = "?";
pub const FULL: &str = "━";
pub const EMPTY: &str = "─";
/// Between two facts.
pub const BETWEEN: &str = "·";
/// Scrollbar thumb and track at the right edge of a menu.
pub const SCROLL_THUMB: &str = "┃";
pub const SCROLL_TRACK: &str = "│";

impl Signs {
    /// `text` with the signs this terminal can show. The width stays the same, except for "…" and
    /// paired arrows.
    pub fn write(self, text: &str) -> String {
        if self == Self::Full || text.is_ascii() {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '●' | '•' => out.push('*'),
                '○' | '◦' => out.push('o'),
                '✓' => out.push('+'),
                '×' | '✗' => out.push('x'),
                '›' => out.push('>'),
                '━' | '┃' | '█' => out.push('#'),
                '─' | '·' | '−' | '–' => out.push('-'),
                '│' => out.push('|'),
                '┌' | '┐' | '└' | '┘' | '┬' | '┴' | '├' | '┤' | '┼' => out.push('+'),
                '↑' if chars.peek() == Some(&'↓') => {
                    chars.next();
                    out.push_str("Up/Down");
                }
                '↑' => out.push('^'),
                '↓' => out.push('v'),
                '←' => out.push('<'),
                '→' => out.push('>'),
                '◇' | '▪' => out.push('*'),
                '▫' => out.push('o'),
                '☐' => out.push_str("[ ]"),
                '☑' => out.push_str("[x]"),
                '…' => out.push_str("..."),
                other => out.push(other),
            }
        }
        out
    }

    /// What the words of the environment say about the letters a terminal can show.
    pub fn known(lookup: impl Fn(&str) -> Option<String>) -> Self {
        if cfg!(windows) {
            return Self::Full;
        }
        let said = ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(|name| lookup(name).filter(|v| !v.is_empty()));
        // A terminal that names no letters at all is most often a new one with an empty setup.
        let plain = said.is_some_and(|v| {
            let v = v.to_lowercase();
            v == "c" || v == "posix" || (v.contains('.') && !v.contains("utf-8") && !v.contains("utf8"))
        });
        if plain { Self::Ascii } else { Self::Full }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_letters_stand_for_each_sign() {
        assert_eq!(Signs::Ascii.write("─●─ Running cargo clippy · 9 s ━━── ✓×–○▪› ←→ +3 −1 …"), "-*- Running cargo clippy - 9 s ##-- +x-o*> <> +3 -1 ...");
        assert_eq!(Signs::Full.write("●"), "●");
        assert_eq!(Signs::Ascii.write("日本"), "日本", "words of the person stay as they are");
    }

    #[test]
    fn the_language_of_the_terminal_says_which_letters_it_shows() {
        let with = |pairs: &'static [(&'static str, &'static str)]| {
            Signs::known(move |name| pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()))
        };
        assert_eq!(with(&[]), Signs::Full);
        assert_eq!(with(&[("LANG", "en_US.UTF-8")]), Signs::Full);
        assert_eq!(with(&[("LANG", "sv_SE.utf8")]), Signs::Full);
        assert_eq!(with(&[("LC_CTYPE", "UTF-8")]), Signs::Full);
        if cfg!(unix) {
            assert_eq!(with(&[("LANG", "en_US.UTF-8"), ("LC_ALL", "C")]), Signs::Ascii);
            assert_eq!(with(&[("LANG", "de_DE.ISO8859-1")]), Signs::Ascii);
        }
    }
}
