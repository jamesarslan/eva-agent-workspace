//! What could come next, as buttons under an answer. The model writes them in a marked block at the
//! end of its answer. The block never shows as text, and only a press of the person sends a step.

const START: &str = "<next>";
const END: &str = "</next>";
const MOST: usize = 3;
const LONGEST: usize = 140;

/// For the model of a conversation with a person who can press a button.
pub(crate) const PROMPT: &str = "When a request is done and something useful could follow, end the answer with up to three next steps, each one short message that the person could send you, like this:\n<next>\nRun the tests on another system too\n</next>\nThey become buttons. Leave the block out when nothing useful follows, and never end with an offer such as \"Want me to ...?\".";

/// How an answer ends.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ending {
    Plain,
    /// "Want me to ...?", with the message that says yes to it.
    Offer(Option<String>),
    /// Something only the person can answer.
    Question,
}

/// An answer without its block, and the steps in it.
pub(crate) fn split(answer: &str) -> (String, Vec<String>) {
    let (mut shown, mut steps, mut block, mut code) = (Vec::new(), Vec::new(), None::<Vec<&str>>, false);
    for line in answer.lines() {
        let word = line.trim();
        code ^= word.starts_with("```") && block.is_none();
        match block.as_mut() {
            None if word == START && !code => block = Some(Vec::new()),
            Some(lines) if word == END => {
                steps = std::mem::take(lines);
                block = None;
            }
            Some(lines) => lines.push(line),
            None => shown.push(line),
        }
    }
    // A block that was never closed is still a block when the answer ends in it.
    let steps = clean(block.as_deref().unwrap_or(&steps));
    if shown.len() == answer.lines().count() {
        return (answer.to_string(), steps);
    }
    (shown.join("\n").trim_end().to_string(), steps)
}

fn clean(lines: &[&str]) -> Vec<String> {
    let mut steps: Vec<String> = Vec::new();
    for line in lines {
        let step = line.trim().trim_start_matches(|c: char| matches!(c, '-' | '*' | '•' | '.' | ')') || c.is_ascii_digit()).trim();
        let step = step.trim_matches(['"', '`', '“', '”']).trim();
        // A step is a message to the agent, never a command of the page.
        let fits = !step.is_empty() && !step.starts_with('/') && step.chars().count() <= LONGEST && !step.chars().any(char::is_control);
        if fits && steps.len() < MOST && !steps.iter().any(|known| known == step) {
            steps.push(step.to_string());
        }
    }
    steps
}

const OFFERS: &[&str] = &[
    "do you want me to ", "want me to ", "would you like me to ", "shall i ", "should i ", "if you want, i can ",
    "if you like, i can ", "if you'd like, i can ", "i can also ", "let me know if you want me to ",
    "let me know if you'd like me to ", "let me know if i should ",
];

/// Read the last sentence of an answer.
pub(crate) fn ending(answer: &str) -> Ending {
    let Some(line) = answer.lines().rev().map(str::trim).find(|line| !line.is_empty()) else { return Ending::Plain };
    let line = line.trim_end_matches(['*', '_', '"', '”', ')', ' ']);
    let body = line.trim_end_matches(['?', '.', '!']);
    let from = body.rfind(['.', '!', '?', ':']).map_or(0, |at| at + 1);
    let last = body[from..].trim_start_matches([' ', '*', '_', '-']).replace('\u{2019}', "'");
    let lower = last.to_lowercase();
    if let Some(offer) = OFFERS.iter().find(|offer| lower.starts_with(**offer)) {
        // Lowercase letters can have another length, so cut the words themselves.
        let what: String = last.chars().skip(offer.chars().count()).collect();
        let one = !lower.contains(" or ") && what.chars().count() < LONGEST - 5 && !what.trim().is_empty();
        return Ending::Offer(one.then(|| format!("Yes, {}", what.trim())));
    }
    if line.ends_with('?') { Ending::Question } else { Ending::Plain }
}

/// The steps after an answer: those the model wrote, or the yes to its offer.
pub(crate) fn after(steps: Vec<String>, ending: Ending) -> Vec<String> {
    match ending {
        Ending::Offer(Some(yes)) if steps.is_empty() => vec![yes],
        _ => steps,
    }
}

/// Holds back the part of a streamed answer that can be the block.
#[derive(Default)]
pub(crate) struct Stream {
    held: String,
    inside: bool,
    code: bool,
    /// What already shows of the last line, which is not whole yet.
    begun: String,
}

impl Stream {
    /// What of `text` can show now.
    pub(crate) fn push(&mut self, text: &str) -> String {
        self.held.push_str(text);
        let mut show = String::new();
        while let Some(end) = self.held.find('\n') {
            let line: String = self.held.drain(..=end).collect();
            self.line(&line, &mut show);
        }
        if !self.inside && (!self.begun.is_empty() || !START.starts_with(self.held.trim_start())) {
            self.begun.push_str(&self.held);
            show.push_str(&std::mem::take(&mut self.held));
        }
        show
    }

    fn line(&mut self, line: &str, show: &mut String) {
        let begun = std::mem::take(&mut self.begun);
        if self.inside {
            self.inside = line.trim() != END;
        } else if begun.is_empty() && line.trim() == START && !self.code {
            self.inside = true;
        } else {
            self.code ^= format!("{begun}{line}").trim_start().starts_with("```");
            show.push_str(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_becomes_steps_and_never_shows() {
        let (shown, steps) = split("It works.\n\n<next>\n- Commit the change\n2. \"Run it on Linux\"\n\nCommit the change\nThird\nFourth\n</next>\n");
        assert_eq!((shown.as_str(), steps), ("It works.", vec!["Commit the change".to_string(), "Run it on Linux".into(), "Third".into()]));
        // Without its end it is still a block, and text after a block stays.
        assert_eq!(split("Done.\n<next>\nGo on"), ("Done.".into(), vec!["Go on".into()]));
        assert_eq!(split("Done.\n<next>\nGo on\n</next>\nSources: a"), ("Done.\nSources: a".into(), vec!["Go on".into()]));
        for plain in ["Use <next> here.\n", "```\n<next>\nitem\n</next>\n```", "", "One\n\n"] {
            assert_eq!(split(plain), (plain.to_string(), vec![]), "{plain:?}");
        }
        assert_eq!(split("Done.\n<next>\n/remote start\n- /mode auto\n</next>").1, Vec::<String>::new());
        assert_eq!(split(&format!("A\n<next>\n{}\n</next>", "long ".repeat(60))).1, Vec::<String>::new());
    }

    #[test]
    fn an_offer_is_no_question_and_a_question_is_no_offer() {
        let yes = |text: &str| Ending::Offer(Some(text.into()));
        for (text, expected) in [
            ("The tests pass. Want me to commit this?", yes("Yes, commit this")),
            ("Done.\n\n**Shall I run them on Linux too?**", yes("Yes, run them on Linux too")),
            ("If you\u{2019}d like, I can add a test.", yes("Yes, add a test")),
            ("Should I push or wait?", Ending::Offer(None)),
            ("Which port should the server use?", Ending::Question),
            ("Is it `a` or `b`?\n", Ending::Question),
            ("Why it broke? The path was wrong.", Ending::Plain),
            ("All done.", Ending::Plain),
            ("", Ending::Plain),
        ] {
            assert_eq!(ending(text), expected, "{text}");
        }
    }

    #[test]
    fn a_streamed_answer_never_shows_a_piece_of_the_block() {
        let whole = "It works.\n  <b>\n```\n<next>\n```\nEnd of it\n<next>\nCommit it\n</next>\nLast < word";
        for size in 1..12 {
            let pieces: Vec<char> = whole.chars().collect();
            let mut stream = Stream::default();
            let shown: String = pieces.chunks(size).map(|piece| stream.push(&piece.iter().collect::<String>())).collect();
            assert_eq!(shown, "It works.\n  <b>\n```\n<next>\n```\nEnd of it\nLast < word", "{size}");
        }
        let mut stream = Stream::default();
        assert_eq!(["Hi", " there\n<ne", "xt>\nCommit", " it"].map(|piece| stream.push(piece)), ["Hi", " there\n", "", ""]);
    }
}
