//! What Eva puts right herself after an engine has written: names that she knows, sounds that are no
//! words, and a model that says the same words again and again.

/// Written the way it is written, whoever hears it. The person's own names come with the take.
const OWN: [&str; 1] = ["eva-d"];
/// No name has more words than this.
const WORDS: usize = 6;
/// Fewer letters fit too many things.
const LEAST: usize = 4;
/// Two words become one name only when it is this long, or when one of them is a single letter or digit
/// as in "Eva D": "to do" and "log in" are not `to-do` and `log-in`.
const JOINED: usize = 6;

/// Letters and digits of any script, all small.
fn letters(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// A name that nobody would write by accident: it has a sign, a digit or a capital inside. The others
/// are everyday words, or an engine writes them right by itself.
fn is_special(name: &str) -> bool {
    name.chars().skip(1).any(|c| !c.is_lowercase() && !c.is_whitespace())
}

/// The names in this text as the person writes them: `demo-repo` for "Demo Repo", `eva-d` for "Eva D".
/// Only names whose letters are all there, in this order, with nothing between them. So no word is
/// ever replaced by another one.
pub fn names(text: &str, known: &[String]) -> String {
    let known: Vec<(String, &str)> = known.iter().map(|name| name.trim()).chain(OWN)
        .filter(|name| is_special(name) && name.split_whitespace().count() <= WORDS)
        .map(|name| (letters(name), name)).filter(|(all, _)| all.chars().count() >= LEAST).collect();
    let words: Vec<&str> = text.split(' ').collect();
    let (mut said, mut at) = (Vec::with_capacity(words.len()), 0);
    while at < words.len() {
        let found = (1..=WORDS.min(words.len() - at)).rev().find_map(|length| fits(&words[at..at + length], &known).map(|word| (length, word)));
        let (length, word) = found.unwrap_or((1, words[at].to_string()));
        said.push(word);
        at += length;
    }
    said.join(" ")
}

/// These words as one name, with the signs around them.
fn fits(words: &[&str], known: &[(String, &str)]) -> Option<String> {
    let (first, last) = (words.first()?, words.last()?);
    // A sign inside, such as a full stop, is the end of something else.
    let ends = |word: &str| word.ends_with([',', '.', ';', ':', '!', '?', ')', '"']);
    if words[..words.len() - 1].iter().any(|word| ends(word)) || words.iter().any(|word| word.is_empty()) {
        return None;
    }
    let before = &first[..first.find(char::is_alphanumeric)?];
    let mut end = last.rfind(char::is_alphanumeric).map(|at| at + last[at..].chars().next().map_or(0, char::len_utf8))?;
    // "demo-repo's" is the name with something behind it.
    for own in ["'s", "’s"] {
        if last[..end].ends_with(own) && last.len() > own.len() {
            end -= own.len();
        }
    }
    let said: Vec<&str> = words[..words.len() - 1].iter().copied().chain([&last[..end]]).collect();
    // "Eva'd" is "Eva would".
    if said.iter().any(|word| word.trim_matches(|c: char| !c.is_alphanumeric()).contains(['\'', '’'])) {
        return None;
    }
    let each: Vec<String> = said.iter().map(|word| letters(word)).collect();
    let all = each.concat();
    if words.len() > 1 && all.chars().count() < JOINED && each.iter().all(|word| word.chars().count() > 1) {
        return None;
    }
    let (_, name) = known.iter().find(|(name, _)| *name == all)?;
    Some(format!("{before}{name}{}", &last[end..]))
}

/// Sounds that people make while they think.
const THINKS: [&str; 5] = ["uh", "uhh", "um", "umm", "uhm"];

/// English without "uh" and "um". Whisper leaves them out by itself. All other words stay, also the
/// ones that somebody takes back, because "I mean" and "no, wait" say what counts.
pub fn without_uh(text: &str) -> String {
    let mut said: Vec<String> = Vec::new();
    let mut begins = false;
    for word in text.split_whitespace() {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        let own = THINKS.iter().any(|sound| bare.strip_prefix(['U', 'u']).is_some_and(|rest| sound[1..] == *rest));
        if !own {
            said.push(if begins { with_capital(word) } else { word.into() });
            begins = false;
            continue;
        }
        begins |= bare.starts_with('U');
        // The end of the sentence stays.
        if let (Some(end), Some(last)) = (word.chars().last().filter(|end| ['.', '?', '!'].contains(end)), said.last_mut()) {
            if !last.ends_with(['.', '?', '!']) {
                last.truncate(last.trim_end_matches([',', ';', ':']).len());
                last.push(end);
            }
        }
    }
    said.join(" ")
}

fn with_capital(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

/// The same few words so many times in a row are the fault of a model. Nobody speaks like that.
const TIMES: usize = 5;
/// The longest part that is looked for, in words.
const PART: usize = 8;

/// Where the text begins to go round in circles: the first word that is said again, and the number
/// of words in one round.
fn circle(words: &[String]) -> Option<(usize, usize, usize)> {
    (0..words.len()).find_map(|from| {
        (1..=PART).find_map(|part| {
            let round = words.get(from..from + part)?;
            let times = words[from..].chunks(part).take_while(|next| *next == round).count();
            // One short word needs more of them: "no, no, no, no, no" is something that people say.
            let enough = if part == 1 { TIMES * 2 } else { TIMES };
            (times >= enough && round.iter().any(|word| !word.is_empty())).then_some((from, part, times))
        })
    })
}

/// A model that goes round in circles, which happens with noise and with sound that was cut off.
pub fn goes_round(text: &str) -> bool {
    circle(&text.split_whitespace().map(letters).collect::<Vec<_>>()).is_some()
}

/// The same text with every circle said once.
pub fn once(text: &str) -> String {
    let mut words: Vec<&str> = text.split_whitespace().collect();
    while let Some((from, part, times)) = circle(&words.iter().map(|word| letters(word)).collect::<Vec<_>>()) {
        words.drain(from + part..from + part * times);
    }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(all: &[&str]) -> Vec<String> {
        all.iter().map(|one| one.to_string()).collect()
    }

    #[test]
    fn a_name_that_was_heard_is_written_as_the_person_writes_it() {
        let known = list(&["demo-forest", "model-picker.js", "OpenClaw", "Gemini 4 Neon", "T3 Code", "docs/voice.md", " "]);
        for (heard, wanted) in [
            ("Restart Eva D and look at Demo Forest.", "Restart eva-d and look at demo-forest."),
            ("Tell Forge to restart EvaD, now", "Tell Forge to restart eva-d, now"),
            ("Open model picker.js (and docs/voice .md)", "Open model-picker.js (and docs/voice.md)"),
            ("open claw's session in \"Demo-Forest\"", "OpenClaw's session in \"demo-forest\""),
            ("gemini 4 neon and T3 code", "Gemini 4 Neon and T3 Code"),
            ("demo-forest is right already", "demo-forest is right already"),
        ] {
            assert_eq!(names(heard, &known), wanted);
        }
    }

    #[test]
    fn no_other_word_changes() {
        let known = list(&["main", "Forge", "Neon", "site", "demo-forest", "a-b", "eva", "ToDo", "to-do", "log-in", "it-is"]);
        for text in [
            "Main thing: forge ahead, the neon site is a B side.",
            "This is a demo. Forest fires are another topic.",
            "The Eva app is open, and there is a lot to do.",
            "The demo for the rest, eva and Eva.",
            "Ask Eva. Do not wait.", "ett  två", "", "今日は。",
            "Log in, it is the first thing to do.", "Eva'd like that, and Eva’d ask.",
        ] {
            assert_eq!(names(text, &known), text);
        }
    }

    #[test]
    fn sounds_that_are_no_words_go_and_every_word_stays() {
        for (heard, wanted) in [
            ("And, uh, three P two.", "And, three P two."),
            ("Yeah, I see. Uh, so yeah, this person, um, one of them.", "Yeah, I see. So yeah, this person, one of them."),
            ("Run git push, um, force, uh, no, just git push, uh.", "Run git push, force, no, just git push."),
            ("Is it done? Um. Uh, um, demo-repo is.", "Is it done? Demo-repo is."),
            ("Um.", ""),
            ("Uh-huh, the UM team hums, I mean, it, it sings.", "Uh-huh, the UM team hums, I mean, it, it sings."),
        ] {
            assert_eq!(without_uh(heard), wanted);
        }
    }

    #[test]
    fn a_model_that_goes_round_in_circles_is_seen() {
        let round = format!("Played the radio bul- {}", "bulk- ".repeat(160));
        assert!(goes_round(&round) && goes_round(&"I'm gonna go ahead. ".repeat(6)));
        assert_eq!(once(&round), "Played the radio bul- bulk-");
        assert_eq!(once(&format!("Yes. {}Done.", "Thank you. ".repeat(7))), "Yes. Thank you. Done.");
        for said in ["no, no, no, no, no, stop it", "one two one two one two test", "", "Run it again and again and again."] {
            assert!(!goes_round(said), "{said}");
            assert_eq!(once(said), said);
        }
    }
}
