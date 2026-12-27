//! Orders search matches by relevance, age and usefulness.
use crate::words::Subject;

/// Notes lose at most half their weight with age, half of that every 45 days.
const HALF_LIFE_DAYS: f64 = 45.0;
/// How much a match loses when it repeats one that was already chosen.
const REPEAT_PENALTY: f64 = 0.5;
/// A newer rule goes in front of an older one on the same subject only when it
/// fits the request about as well. Otherwise the request asks for the older.
const EQUAL_FIT: f64 = 0.8;

/// One search match. Higher `relevance` is better, so pass BM25 with its sign turned.
#[derive(Clone, Copy, Debug)]
pub struct Candidate<'a> {
    pub text: &'a str,
    pub relevance: f64,
    pub age_days: f64,
    /// Constraints and decisions hold until someone changes them. They never
    /// lose weight with age or because another one looks alike.
    pub lasting: bool,
    pub helpful: f64,
    pub unhelpful: f64,
    /// Matches with the same group count together towards `Rules::per_group`.
    pub group: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub struct Rules {
    pub limit: usize,
    /// Matches below this share of the best match are left out. 0 keeps all.
    pub floor: f64,
    pub per_group: usize,
    /// Let repeats give way to other matches, and put a newer answer to the
    /// same question in front of the older one.
    pub distinct: bool,
}

fn weight(c: &Candidate) -> f64 {
    let age = if c.lasting { 1.0 } else { 0.5 + 0.5 * 0.5_f64.powf(c.age_days.max(0.0) / HALF_LIFE_DAYS) };
    // 1 without votes, up to 1.5 for a note that keeps helping, down to 0.5.
    let useful = 0.5 + (1.0 + c.helpful) / (2.0 + c.helpful + c.unhelpful);
    c.relevance.max(0.0) * age * useful
}

/// Whether two rules may answer the same question and `new` is the later one.
/// Never a reason to leave the older one out: "Never deploy the web app on
/// Fridays" and "Never deploy the billing app on Fridays" both hold.
fn newer_answer(new: usize, old: usize, all: &[Candidate], subjects: &[Subject]) -> bool {
    let (a, b) = (&all[new], &all[old]);
    a.lasting && b.lasting
        && a.group == b.group
        && a.age_days < b.age_days
        && a.relevance >= b.relevance * EQUAL_FIT
        && subjects[new].same(&subjects[old])
}

/// Returns the positions of the matches to use, best first.
/// Equal matches keep the order in which the caller passed them.
pub fn rank(all: &[Candidate], rules: Rules) -> Vec<usize> {
    let subjects: Vec<Subject> = all.iter()
        .map(|c| if rules.distinct { Subject::of(c.text) } else { Subject::default() })
        .collect();
    let best = all.iter().map(|c| c.relevance).fold(0.0, f64::max);
    let mut left: Vec<(usize, f64)> = all.iter().enumerate()
        .filter(|(_, c)| c.relevance >= best * rules.floor)
        .map(|(i, c)| (i, weight(c)))
        .collect();
    let mut chosen: Vec<usize> = Vec::new();
    while chosen.len() < rules.limit && !left.is_empty() {
        let mut next = 0;
        for i in 1..left.len() {
            if left[i].1 > left[next].1 {
                next = i;
            }
        }
        if rules.distinct {
            while let Some(newer) = left.iter().position(|(i, _)| newer_answer(*i, left[next].0, all, &subjects)) {
                next = newer;
            }
        }
        let (index, _) = left.remove(next);
        let group = all[index].group;
        chosen.push(index);
        if chosen.iter().filter(|i| all[**i].group == group).count() >= rules.per_group {
            left.retain(|(i, _)| all[*i].group != group);
        }
        if rules.distinct {
            for (i, score) in &mut left {
                let alike = subjects[*i].similarity(&subjects[index]);
                if !all[*i].lasting || alike == 1.0 {
                    *score *= 1.0 - REPEAT_PENALTY * alike;
                }
            }
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: Rules = Rules { limit: 5, floor: 0.15, per_group: usize::MAX, distinct: true };

    fn note(text: &str, relevance: f64) -> Candidate<'_> {
        Candidate { text, relevance, age_days: 0.0, lasting: false, helpful: 0.0, unhelpful: 0.0, group: "" }
    }

    #[test]
    fn weak_matches_stay_out_unless_the_caller_asks_for_everything() {
        let all = [note("release list", 0.1), note("lantern finish", 1.0), note("lantern glass", 0.4)];
        assert_eq!(rank(&all, RULES), [1, 2]);
        assert_eq!(rank(&all, Rules { floor: 0.0, ..RULES }), [1, 2, 0]);
        assert!(rank(&[], RULES).is_empty());
    }

    #[test]
    fn age_lowers_a_lesson_but_never_a_rule() {
        let old = Candidate { age_days: 400.0, ..note("print slowly", 1.0) };
        let new = note("clean the bed", 0.7);
        assert_eq!(rank(&[old, new], RULES), [1, 0]);
        assert_eq!(rank(&[Candidate { lasting: true, ..old }, new], RULES), [0, 1]);
        // A note dated in the future counts as new, not as better than new.
        let ahead = Candidate { age_days: -400.0, ..note("print slowly", 0.9) };
        assert_eq!(rank(&[ahead, note("clean the bed", 1.0)], RULES), [1, 0]);
    }

    #[test]
    fn votes_move_a_note_without_hiding_it() {
        let praised = Candidate { helpful: 6.0, ..note("dry the filament", 0.8) };
        let disliked = Candidate { unhelpful: 6.0, ..note("skip the test", 1.0) };
        assert_eq!(rank(&[disliked, note("level the bed", 0.7), praised], RULES), [2, 1, 0]);
    }

    #[test]
    fn a_newer_decision_goes_first_and_the_older_one_stays() {
        let jade = Candidate { lasting: true, age_days: 30.0, ..note("Lantern finish is jade", 1.0) };
        let teal = Candidate { lasting: true, age_days: 2.0, ..note("Lantern finish is teal", 0.95) };
        assert_eq!(rank(&[jade, teal], RULES), [1, 0]);
        assert_eq!(rank(&[jade, teal], Rules { distinct: false, ..RULES }), [0, 1]);
        // The request names the older one, so both are useful.
        assert_eq!(rank(&[jade, Candidate { relevance: 0.5, ..teal }], RULES), [0, 1]);
        // Notes from another place never go in front of this one.
        assert_eq!(rank(&[jade, Candidate { group: "other", ..teal }], RULES), [0, 1]);
    }

    #[test]
    fn two_rules_that_look_alike_both_reach_a_crowded_result() {
        let rule = |text, age_days, relevance| Candidate { lasting: true, age_days, ..note(text, relevance) };
        let all = [rule("Never deploy the web app on Fridays", 9.0, 1.0), rule("Never deploy the billing app on Fridays", 2.0, 1.0),
            note("deploy logs live in the archive", 0.8), note("the Friday call is at noon", 0.8)];
        assert_eq!(rank(&all, Rules { limit: 2, ..RULES }), [1, 0]);
        // The same rule saved twice needs its room only once.
        let copy = [all[0], rule("Never deploy the web app on Fridays", 2.0, 1.0), all[2]];
        assert_eq!(rank(&copy, Rules { limit: 2, ..RULES }), [1, 2]);
    }

    #[test]
    fn repeats_give_way_to_something_new() {
        let all = [note("export the report weekly", 1.0), note("export the report weekly", 0.9),
            note("invoice numbers start at 100", 0.6)];
        assert_eq!(rank(&all, Rules { limit: 2, ..RULES }), [0, 2]);
    }

    #[test]
    fn one_group_cannot_fill_the_result() {
        let all: Vec<_> = ["a", "a", "a", "b"].iter().zip([1.0, 0.9, 0.8, 0.3])
            .map(|(group, score)| Candidate { group, ..note("lantern", score) }).collect();
        let rules = Rules { per_group: 2, distinct: false, ..RULES };
        assert_eq!(rank(&all, rules), [0, 1, 3]);
    }

    #[test]
    fn equal_matches_keep_the_callers_order() {
        let all = [note("first", 1.0), note("second", 1.0), note("third", 1.0)];
        assert_eq!(rank(&all, RULES), [0, 1, 2]);
    }
}
