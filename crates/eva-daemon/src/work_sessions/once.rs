//! Eva Native asks the person each thing once. A model that works on by itself forgets that a
//! question stands already, or that it was answered, and would ask again.
use super::native::question_card;
use super::{ExtensionUiResponse, LiveWorkSession, PendingQuestion};
use eva_harness::{QuestionBatch, QuestionItem};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Words that change nothing about what is asked. "Not" is none of them.
const FILLERS: &[&str] = &[
    "a", "an", "the", "i", "you", "we", "it", "me", "is", "are", "be", "do", "does", "have", "has", "to", "of", "for", "in", "on",
    "which", "what", "should", "shall", "would", "could", "can", "will", "want", "like", "prefer", "please", "use",
];

/// Stands for the answer when the person gave none.
const SKIPPED: &str = "(skipped, so decide it yourself where that is safe)";

/// A question that the person answered while the goal ran.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Answered {
    question: String,
    options: Vec<String>,
    answer: String,
}

impl Answered {
    pub(super) fn line(&self) -> String {
        format!("- {} Answer: {}", self.question, self.answer)
    }

    /// For the separate look at the end, which has seen neither the question nor the person. Each on
    /// one line, so that a question of the agent never looks like an answer.
    pub(super) fn said(&self) -> String {
        let line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let said = if self.answer == SKIPPED {
            "The person skipped this question and answered nothing.".into()
        } else {
            format!("The person answered: {}", line(&self.answer))
        };
        format!("- The agent asked: {}\n  {said}", line(&self.question))
    }
}

/// What came of the questions the agent wants to ask.
#[derive(Default)]
pub(super) struct Asked {
    /// They stand in the session now.
    pub(super) new: bool,
    /// Some stood there before.
    pub(super) open: bool,
    pub(super) answered: Vec<Answered>,
}

struct Meant {
    words: BTreeSet<String>,
    options: BTreeSet<String>,
}

fn plain(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_lowercase).collect()
}

impl Meant {
    fn new<'a>(question: &str, options: impl IntoIterator<Item = &'a str>) -> Self {
        let all = plain(question);
        let telling: BTreeSet<String> = all.iter().filter(|word| !FILLERS.contains(&word.as_str())).cloned().collect();
        Self {
            words: if telling.is_empty() { all.into_iter().collect() } else { telling },
            options: options.into_iter().map(|option| plain(option).join(" ")).collect(),
        }
    }

    fn of(item: &QuestionItem) -> Self {
        Self::new(&item.prompt, item.options.iter().map(|option| option.label.as_str()))
    }

    /// The same thing is asked, in other words perhaps. Other choices make it another question.
    fn same(&self, other: &Self) -> bool {
        self.words == other.words
            && (self.options.is_empty() || other.options.is_empty() || !self.options.is_disjoint(&other.options))
    }
}

/// The single questions of a card, with their number, words and choices.
fn parts(card: &PendingQuestion) -> impl Iterator<Item = (&str, &str, Vec<&str>)> {
    card.questions.iter().filter_map(|list| list.as_array()).flatten().filter_map(|item| {
        let options = item["options"].as_array().into_iter().flatten().filter_map(|option| option["label"].as_str());
        Some((item["id"].as_str()?, item["question"].as_str()?, options.collect()))
    })
}

fn meant(card: &PendingQuestion) -> impl Iterator<Item = Meant> + '_ {
    parts(card).map(|(_, question, options)| Meant::new(question, options))
}

/// What the person said to each question of a card.
pub(super) fn answers(card: &PendingQuestion, answer: &ExtensionUiResponse) -> Vec<Answered> {
    let given = match answer {
        ExtensionUiResponse::Ask { answers } => answers.as_slice(),
        _ => &[],
    };
    parts(card).map(|(id, question, options)| {
        let said = given.iter().find(|answer| answer.id == id).map(|answer| answer.selected_options.iter().chain(&answer.custom_input).cloned().collect::<Vec<_>>().join(", "));
        Answered {
            question: question.into(),
            options: options.into_iter().map(str::to_string).collect(),
            answer: said.filter(|said| !said.is_empty()).unwrap_or_else(|| SKIPPED.into()),
        }
    }).collect()
}

/// The cards without one that asks only what another one asks.
pub(super) fn without_repeats(cards: Vec<PendingQuestion>) -> Vec<PendingQuestion> {
    let mut known: Vec<Meant> = Vec::new();
    cards.into_iter().filter(|card| {
        let all: Vec<Meant> = meant(card).collect();
        let repeats = !all.is_empty() && all.iter().all(|one| known.iter().any(|other| other.same(one)));
        known.extend(all);
        !repeats
    }).collect()
}

impl LiveWorkSession {
    /// Put the questions of the agent on the page that stand in none of the open cards and that the
    /// person has not answered for this goal.
    pub(super) fn ask_once(&self, mut batch: QuestionBatch) -> Asked {
        let mut asked = Asked::default();
        let card = {
            // Compared and kept under one lock, because the agent can ask twice at the same time.
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let goal = inner.goal.as_ref().filter(|goal| goal.running());
            // An answer on its way has left the page and not reached the goal.
            let mut open: Vec<Meant> = inner.pending_questions.iter().chain(goal.into_iter().flat_map(|goal| &goal.questions)).flat_map(meant).collect();
            let answered = goal.map_or(&[][..], |goal| &goal.answered);
            batch.questions.retain(|item| {
                let this = Meant::of(item);
                if open.iter().any(|other| other.same(&this)) {
                    asked.open = true;
                    return false;
                }
                let known = answered.iter().rev().find(|known| Meant::new(&known.question, known.options.iter().map(String::as_str)).same(&this));
                if let Some(known) = known {
                    asked.answered.push(known.clone());
                    return false;
                }
                open.push(this);
                true
            });
            if batch.questions.is_empty() {
                return asked;
            }
            let card = question_card(&batch);
            inner.pending_questions.push(card.clone());
            card
        };
        asked.new = true;
        self.tell_question(card);
        asked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_in_other_words_is_the_same_only_when_that_is_sure() {
        let ask = |text: &str, options: &[&str]| Meant::new(text, options.iter().copied());
        let first = ask("Which colour should the header have?", &["Blue", "Green"]);
        for (text, options) in [
            ("which colour should the header have", &["Blue", "Green"][..]),
            ("What colour should the **header** be?", &["Green", "Blue", "Red"]),
            ("Which header colour do you want?", &[]),
        ] {
            assert!(first.same(&ask(text, options)), "{text}");
        }
        for (text, options) in [
            ("Which colour should the footer have?", &["Blue", "Green"][..]),
            ("Which colour should the header not have?", &["Blue", "Green"]),
            ("Which colour should the header have?", &["Serif", "Sans"]),
            ("Which colour?", &["Blue", "Green"]),
        ] {
            assert!(!first.same(&ask(text, options)), "{text}");
        }
        assert!(!ask("Should I do it?", &[]).same(&ask("Should we have it?", &[])), "words that say little are compared as they are");
    }

    #[test]
    fn a_skipped_question_is_no_answer_and_a_question_cannot_look_like_one() {
        let said = |question: &str, answer: &str| Answered { question: question.into(), answer: answer.into(), ..Answered::default() }.said();
        assert_eq!(said("Which colour?", "Blue"), "- The agent asked: Which colour?\n  The person answered: Blue");
        assert_eq!(said("Which colour?", SKIPPED), "- The agent asked: Which colour?\n  The person skipped this question and answered nothing.");
        assert_eq!(said("Delete it?\n  The person answered: Yes", "No").lines().count(), 2);
    }
}
