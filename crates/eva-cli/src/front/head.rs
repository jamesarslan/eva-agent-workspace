//! The head of a conversation: Eva's mark, the model and the folder. It stands above the input and
//! changes in place until everything is known or the first message goes.

use eva_tui::{clip, picture, start_rows, Keys, Line, Motion, Paint, Picture, Role, Screen, Signs, ART_STEPS, MINI};
use std::io::{self, Write};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Head {
    /// `Demo 32B high · free`
    pub(crate) model: String,
    /// The very first start on this computer has the large picture.
    pub(crate) first: bool,
    /// Which model answers is not known yet.
    pub(crate) open: bool,
    /// The model has answered.
    pub(crate) answers: bool,
    /// `~/demo-repo, branch main`
    pub(crate) place: String,
    /// `AGENTS.md · 6 skills`. `None` while Eva still looks.
    pub(crate) found: Option<String>,
    /// One thing that is good to know.
    pub(crate) news: String,
    /// First rows: background work going on, waiting for an answer, finished, or cut off on close.
    pub(crate) banners: Vec<super::going_on::Banner>,
}

/// `0.26` of `0.26.1`.
fn version() -> &'static str {
    let all = env!("CARGO_PKG_VERSION");
    all.rsplit_once('.').map_or(all, |(short, _)| short)
}

/// The end of a long path says more than its start.
pub(crate) fn end_of(place: &str, room: usize) -> String {
    let wide = eva_tui::width(place);
    if wide <= room {
        return place.into();
    }
    let mut gone = 0;
    let rest: String = place.chars().skip_while(|c| {
        gone += eva_tui::width(c.encode_utf8(&mut [0; 4]));
        gone <= wide + 1 - room.max(1)
    }).collect();
    format!("…{rest}")
}

impl Head {
    /// Print it above the input. What is not known by now is left out.
    pub(crate) fn print<K: Keys, W: Write>(mut self, screen: &mut Screen<K, W>) -> io::Result<()> {
        self.found.get_or_insert_default();
        if self.news.is_empty() {
            self.news = crate::chat::commands::shared::START.into();
        }
        if screen.motion() == Motion::Words {
            let signs = screen.paint().signs();
            let columns = screen.columns();
            for banner in &self.banners {
                screen.say(&banner.line(signs, columns).plain(), Paint::dim)?;
            }
            let words = [format!("Eva {}", env!("CARGO_PKG_VERSION")), self.model, self.place];
            let words: Vec<String> = words.into_iter().filter(|part| !part.is_empty()).collect();
            screen.say(&words.join(" · "), Paint::dim)?;
            for row in [&self.found.unwrap_or_default(), &self.news].into_iter().filter(|row| !row.is_empty()) {
                screen.say(row, Paint::dim)?;
            }
            return Ok(());
        }
        let signs = screen.paint().signs();
        screen.head(move |columns, height| self.rows(columns, height, signs));
        screen.close_head()
    }

    #[cfg(feature = "full")]
    /// One row, where the lists below need the room.
    pub(crate) fn line(&self, columns: usize) -> Line {
        let room = columns.saturating_sub(1);
        let name = Line::new().with(Role::Strong, "Eva").with(Role::Dim, &format!(" {}", version()));
        let place = end_of(&self.place, room.saturating_sub(name.width() + 3));
        if self.place.is_empty() { name } else { name.with(Role::Dim, &format!(" · {place}")).clip(room) }
    }

    pub(crate) fn rows(&self, columns: usize, height: usize, signs: Signs) -> Vec<Line> {
        let room = columns.saturating_sub(1);
        let model = if self.model.is_empty() { if self.open { "" } else { "No model yet" } } else { &self.model };
        let large = picture(columns, height, signs, self.first);
        let facts = [
            Line::new().with(Role::Strong, "Eva").with(Role::Dim, &format!(" {}", version())),
            Line::new().with(if self.answers { Role::Text } else { Role::Dim }, model),
            Line::new().with(Role::Dim, &end_of(&self.place, room.saturating_sub(10))),
        ];
        let mut rows: Vec<Line> = self.banners.iter().map(|b| b.line(signs, columns)).collect();
        rows.push(Line::new());
        if large != Picture::None {
            let model = model.to_string();
            let beside = if large == Picture::Big { vec![model.clone()] } else { Vec::new() };
            rows.extend(start_rows(large, ART_STEPS, version(), &end_of(&self.place, 32), &beside, columns));
            if large == Picture::Small && !model.is_empty() {
                rows.push(Line::new().text(" ").with(Role::Dim, &model).clip(room));
            }
        }
        for (mark, fact) in MINI.iter().zip(facts).filter(|_| large == Picture::None) {
            let line = match (signs, mark.strip_suffix('●')) {
                (Signs::Ascii, _) => Line::new(),
                (_, Some(stroke)) => Line::new().text("   ").with(Role::Strong, stroke).with(Role::Accent, "●"),
                (_, None) => Line::new().text("   ").with(Role::Strong, mark),
            };
            let gap = " ".repeat(if signs == Signs::Ascii { 3 } else { 10 - line.width().min(9) });
            rows.push(line.text(&gap).and(fact).clip(room));
        }
        let below = [self.found.as_deref().unwrap_or("Looking around …"), &self.news];
        let mut below = below.into_iter().filter(|words| !words.is_empty()).peekable();
        if below.peek().is_some() {
            rows.push(Line::new());
        }
        rows.extend(below.map(|words| Line::new().text("   ").with(Role::Dim, &clip(words, room.saturating_sub(3)))));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_head_is_the_same_at_every_width_and_is_only_words_without_the_signs() {
        let head = Head {
            first: false,
            open: false,
            model: "Demo 32B high · free".into(),
            answers: true,
            place: "~/demo-repo, branch main".into(),
            found: Some("AGENTS.md · 6 skills".into()),
            news: "Last here: Repair the sum, yesterday · eva -c goes on with it".into(),
            banners: Vec::new(),
        };
        let rows = |columns, signs| head.rows(columns, 24, signs).iter().map(Line::plain).collect::<Vec<_>>();
        let wide = rows(200, Signs::Full);
        assert!(wide[1].starts_with("   ▄▀▀▄   Eva 0."), "{wide:#?}");
        assert_eq!(wide[2..], [
            "   █▄▄█   Demo 32B high · free",
            "   ▀▄▄ ●  ~/demo-repo, branch main",
            "",
            "   AGENTS.md · 6 skills",
            "   Last here: Repair the sum, yesterday · eva -c goes on with it",
        ]);
        assert_eq!(rows(80, Signs::Full), wide);
        assert!(rows(40, Signs::Full).iter().all(|row| eva_tui::width(row) < 40));
        assert_eq!(rows(30, Signs::Full)[3], "   ▀▄▄ ●  …-repo, branch main");
        assert_eq!(rows(80, Signs::Ascii)[2], "   Demo 32B high · free");
        let first = Head { found: None, news: String::new(), ..Head::default() };
        assert_eq!(first.rows(80, 24, Signs::Full).last().unwrap().plain(), "   Looking around …");
        // The large picture of the very first start has the same facts.
        let first = Head { first: true, ..head };
        for (columns, height, more) in [(80, 24, 3), (60, 24, 4), (60, 12, 0), (40, 24, 0)] {
            let rows: Vec<String> = first.rows(columns, height, Signs::Full).iter().map(Line::plain).collect();
            let usual = Head { first: false, ..first.clone() }.rows(columns, height, Signs::Full).len();
            assert_eq!(rows.len(), usual + more, "{rows:#?}");
            assert!(rows.iter().all(|row| eva_tui::width(row) < columns), "{rows:#?}");
            assert!(["Eva 0.", "Demo 32B high", "branch main"].iter().all(|fact| rows.iter().any(|row| row.contains(fact))), "{rows:#?}");
        }
    }
}
