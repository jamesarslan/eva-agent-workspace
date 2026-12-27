//! When a sentence says that a routine runs, such as "on the first Monday of each month at 9".
//! Rules only and English only: no model is asked. What Eva cannot keep is named and never turned
//! into another schedule.
use super::{
    days, parse_after_run_from_tokens, parse_time_at, parse_word_number, tokenize_spans, RoutineSchedule, ScheduleKind,
    SpanToken, MAX_EVERY_HOURS,
};
use chrono::{Datelike, Duration, NaiveDate};

pub(super) enum When {
    /// A schedule, and the words that said it.
    Known(RoutineSchedule, Vec<usize>),
    /// The words of a rule that no schedule of Eva can keep.
    Cannot(String),
    Unsaid,
}

/// The days, the hours or the words that were found, with their places in the sentence.
type Found<T> = Option<(T, Vec<usize>)>;

struct Sentence<'a> {
    text: &'a str,
    tokens: Vec<SpanToken>,
}

fn schedule(kind: ScheduleKind, on: Option<String>, time: Option<String>) -> RoutineSchedule {
    RoutineSchedule { kind, time, hours: None, when: None, on }
}

pub(super) fn read(text: &str, today: NaiveDate) -> When {
    let said = Sentence { text, tokens: tokenize_spans(text) };
    if let Some((when, used)) = parse_after_run_from_tokens(&said.tokens) {
        return When::Known(RoutineSchedule { when: Some(when), ..schedule(ScheduleKind::AfterRun, None, None) }, used);
    }
    let found = said.by_clock(today);
    // The first rule of a sentence is the schedule. A later one belongs to the request.
    let from = found.as_ref().and_then(|(_, used)| used.iter().min()).copied().unwrap_or(usize::MAX);
    if let Some((first, last)) = said.unknown().filter(|(first, _)| *first < from) {
        return When::Cannot(said.phrase(first, last));
    }
    match found {
        Some((schedule, used)) => match said.limit(&used) {
            Some(end) => When::Cannot(said.phrase(from, end)),
            None => When::Known(schedule, used),
        },
        None => When::Unsaid,
    }
}

/// A rule about when that stands in a request, although `schedule` does not keep it: "if today is
/// not the first Monday, do nothing". The person would read one time and get another.
pub(crate) fn hidden_rule(request: &str, schedule: &RoutineSchedule) -> Option<String> {
    let days = |s: &RoutineSchedule| s.on.as_deref().map(|on| on.split(" from ").next().unwrap_or(on).to_owned());
    request.split(['.', ';', '\n']).find_map(|part| {
        let said = Sentence { text: part, tokens: tokenize_spans(part) };
        said.condition().map(|(first, last)| said.phrase(first, last)).or_else(|| match read(part, NaiveDate::default()) {
            When::Cannot(rule) if part.trim_start().starts_with(&rule) => Some(rule),
            When::Known(rule, used) if used.contains(&0) => {
                let special = rule.kind == ScheduleKind::Monthly || rule.on.as_deref().is_some_and(|on| on.contains(" every "));
                let last = used.iter().max().copied().unwrap_or(0);
                (special && (rule.kind, days(&rule)) != (schedule.kind, days(schedule))).then(|| said.phrase(0, last))
            }
            _ => None,
        })
    })
}

impl Sentence<'_> {
    fn word(&self, at: usize) -> &str {
        self.tokens.get(at).map_or("", |t| t.clean.as_str())
    }

    /// Whether a comma or another mark follows this word.
    fn ends(&self, at: usize) -> bool {
        self.tokens.get(at).is_none_or(|t| self.text[t.start..t.end].ends_with([',', ';', ':', '.', '!', '?']))
    }

    fn phrase(&self, first: usize, last: usize) -> String {
        let last = last.min(self.tokens.len() - 1);
        self.text[self.tokens[first].start..self.tokens[last].end].trim_end_matches([',', ';', ':', '.']).to_owned()
    }

    fn by_clock(&self, today: NaiveDate) -> Found<RoutineSchedule> {
        let first = |used: &[usize]| used.iter().min().copied().unwrap_or(usize::MAX);
        let cadence = self.cadence(today);
        if let Some((hours, mut used)) = self.hours() {
            let window = self.window(used[used.len() - 1] + 1, hours);
            let twice = self.times(&used).filter(|(times, _)| self.word(used[0]) == "twice" && times.len() == 2);
            used.extend(window.iter().flat_map(|(_, places)| places));
            // "every 2 hours on weekdays", "every weekday every 2 hours"
            let beside = cadence.clone().filter(|(.., days)| {
                !days.iter().any(|at| used.contains(at)) && days.iter().any(|&at| used.iter().any(|&u| u.abs_diff(at) == 1))
            });
            if let Some((times, places)) = twice {
                let times: Vec<String> = times.iter().map(|(hour, minute)| format!("{hour:02}:{minute:02}")).collect();
                return Some((schedule(ScheduleKind::Daily, None, days::times(&times.join(","))), [used, places].concat()));
            }
            if window.is_some() || beside.is_some() {
                let (kind, on, days) = beside.unwrap_or((ScheduleKind::Daily, None, Vec::new()));
                let times = window.map(|(times, _)| times).or_else(|| days::between((0, 0), (23, 59), hours));
                return Some((schedule(kind, on, times), [used, days].concat()));
            }
            if cadence.as_ref().is_none_or(|(.., days)| used[0] < first(days)) {
                return Some((RoutineSchedule { hours: Some(hours), ..schedule(ScheduleKind::EveryHours, None, None) }, used));
            }
        }
        let (kind, on, mut used) = cadence?;
        let time = self.times(&used);
        // One date needs a time. The others start in the morning, or when the sentence says so.
        if kind == ScheduleKind::Once && time.is_none() {
            return None;
        }
        let said = |words: &[&str]| used.iter().any(|&at| words.contains(&self.word(at)));
        let late = said(&["evening", "night", "tonight"]);
        let usual = if said(&["evening"]) { 18 } else if said(&["night"]) { 21 } else { 8 };
        let (mut times, places) = time.unwrap_or((vec![(usual, 0)], Vec::new()));
        let half = |at: &usize| ["am", "pm", "a.m.", "p.m."].iter().any(|end| self.word(*at).ends_with(end));
        if late && !places.iter().any(half) {
            times.iter_mut().filter(|(hour, _)| (1..=11).contains(hour)).for_each(|(hour, _)| *hour += 12);
        }
        used.extend(places);
        if kind == ScheduleKind::Once {
            // "tomorrow at 9, once"
            let beside: Vec<usize> = (0..self.tokens.len()).filter(|&at| self.word(at) == "once" && used.iter().any(|&u| u.abs_diff(at) == 1)).collect();
            used.extend(beside);
        }
        let times: Vec<String> = times.into_iter().map(|(hour, minute)| format!("{hour:02}:{minute:02}")).collect();
        Some((schedule(kind, on, days::times(&times.join(","))), used))
    }

    /// "every 6 hours", "hourly", "twice a day".
    fn hours(&self) -> Found<u32> {
        let hour = |at: usize| matches!(self.word(at), "hour" | "hours" | "hr" | "hrs");
        let twice = (0..self.tokens.len()).find_map(|i| match (self.word(i), self.word(i + 1), self.word(i + 2)) {
            ("twice", "a", "day") => Some((12, vec![i, i + 1, i + 2])),
            ("twice", "daily", _) => Some((12, vec![i, i + 1])),
            _ => None,
        });
        twice.or_else(|| (0..self.tokens.len()).find_map(|i| match self.word(i) {
            "hourly" => Some((1, vec![i])),
            "once" if self.word(i + 1) == "an" && hour(i + 2) => Some((1, vec![i, i + 1, i + 2])),
            "every" | "each" if hour(i + 1) => Some((1, vec![i, i + 1])),
            // "every twenty four hours"
            "every" | "each" if self.word(i + 1) == "twenty" && hour(i + 3) => {
                let ones = parse_word_number(self.word(i + 2)).filter(|ones| (1..=9).contains(ones))?;
                Some((20 + ones, vec![i, i + 1, i + 2, i + 3]))
            }
            "every" | "each" if hour(i + 2) => {
                let hours = days::every_nth(self.word(i + 1)).and_then(|hours| u32::try_from(hours).ok());
                hours.filter(|hours| (1..=MAX_EVERY_HOURS).contains(hours)).map(|hours| (hours, vec![i, i + 1, i + 2]))
            }
            _ => None,
        }))
    }

    /// "between 9 and 18" or "from 9 to 17:30" right after the hours, as single times.
    fn window(&self, at: usize, hours: u32) -> Found<String> {
        let ends: &[&str] = match self.word(at) {
            "between" => &["and"],
            "from" => &["to", "until", "till"],
            _ => return None,
        };
        let (hour, minute, long) = parse_time_at(&self.tokens, at + 1, true)?;
        let middle = at + 1 + long;
        let (last_hour, last_minute, last_long) = parse_time_at(&self.tokens, middle + 1, true).filter(|_| ends.contains(&self.word(middle)))?;
        let times = days::between((hour, minute), (last_hour, last_minute), hours)?;
        Some((times, (at..middle + 1 + last_long).collect()))
    }

    /// The days: every day, weekdays, chosen days, days of a month or one date.
    fn cadence(&self, today: NaiveDate) -> Option<(ScheduleKind, Option<String>, Vec<usize>)> {
        let first = |used: &[usize]| used.iter().min().copied().unwrap_or(usize::MAX);
        let special = (0..self.tokens.len()).find_map(|i| {
            let month = self.month(i).map(|(on, used)| (ScheduleKind::Monthly, Some(on), used));
            month.or_else(|| self.weeks(i).map(|(on, used)| (ScheduleKind::Weekly, Some(on), used)))
        });
        let plain = self.weekdays().map(|used| (ScheduleKind::Weekdays, None, used))
            .or_else(|| self.daily().map(|used| (ScheduleKind::Daily, None, used)))
            .or_else(|| self.day_or_date(today).map(|((kind, on), used)| (kind, Some(on), used)));
        match (special, plain) {
            (Some(special), Some(plain)) => Some(if first(&special.2) <= first(&plain.2) { special } else { plain }),
            (special, plain) => special.or(plain),
        }
    }

    fn weekdays(&self) -> Option<Vec<usize>> {
        (0..self.tokens.len()).find_map(|i| match (self.word(i), self.word(i + 1), self.word(i + 2)) {
            ("every" | "each" | "on", "weekday" | "weekdays", _) => Some(vec![i, i + 1]),
            ("weekday" | "weekdays" | "mon-fri", ..) => Some(vec![i]),
            ("monday" | "mon", "to" | "through" | "-", "friday" | "fri") => Some(vec![i, i + 1, i + 2]),
            _ => None,
        })
    }

    fn daily(&self) -> Option<Vec<usize>> {
        (0..self.tokens.len()).find_map(|i| match (self.word(i), self.word(i + 1), self.word(i + 2)) {
            ("every" | "each", "day" | "morning" | "evening" | "night", _) => Some(vec![i, i + 1]),
            ("daily" | "everyday", ..) => Some(vec![i]),
            ("once", "a", "day") => Some(vec![i, i + 1, i + 2]),
            _ => None,
        })
    }

    /// One time of day, or several: "at 9, 12 and 15:30".
    fn times(&self, taken: &[usize]) -> Found<Vec<(u32, u32)>> {
        let free = |at: usize| !taken.contains(&at);
        let start = (0..self.tokens.len()).filter(|&i| free(i)).find_map(|i| {
            let time = parse_time_at(&self.tokens, i + 1, true).filter(|_| self.word(i) == "at")?;
            Some((i, i + 1, time))
        });
        let start = start.or_else(|| (0..self.tokens.len()).filter(|&i| free(i)).find_map(|i| Some((i, i, parse_time_at(&self.tokens, i, false)?))));
        let (first, at, (hour, minute, long)) = start?;
        let (mut times, mut end) = (vec![(hour, minute)], at + long);
        loop {
            let and = self.word(end) == "and";
            if !and && !self.ends(end - 1) {
                break;
            }
            let at = end + usize::from(and);
            // "at 8, 3 bullets" is one time.
            let bare = |long: usize| self.ends(at + long - 1) || matches!(self.word(at + long), "and" | "on" | "every" | "each" | "daily");
            let more = parse_time_at(&self.tokens, at, false).or_else(|| parse_time_at(&self.tokens, at, true).filter(|(.., long)| bare(*long)));
            let Some((hour, minute, long)) = more.filter(|_| free(at)) else { break };
            times.push((hour, minute));
            end = at + long;
        }
        Some((times, (first..end).collect()))
    }

    /// Weekday names from here on, joined by commas, "and" or a repeated "every".
    fn day_names(&self, mut at: usize) -> (Vec<usize>, Vec<usize>) {
        let (mut names, mut used, mut pending) = (Vec::new(), Vec::new(), Vec::new());
        while at < self.tokens.len() {
            if let Some(day) = days::day(self.word(at)) {
                names.push(day);
                used.append(&mut pending);
                used.push(at);
            } else if !names.is_empty() && matches!(self.word(at), "and" | "or" | "&" | "on" | "every") {
                pending.push(at);
            } else {
                break;
            }
            at += 1;
        }
        (names, used)
    }

    /// "every second week on Friday", "every other Monday", "on Mondays every 3 weeks".
    fn weeks(&self, i: usize) -> Found<String> {
        let week = |at: usize| matches!(self.word(at), "week" | "weeks");
        let (every, mut used) = match self.word(i) {
            "fortnightly" | "biweekly" => (2, vec![i]),
            "every" if self.word(i + 1) == "fortnight" => (2, vec![i, i + 1]),
            "every" | "each" if week(i + 2) => (days::every_nth(self.word(i + 1))?, vec![i, i + 1, i + 2]),
            "every" | "each" if matches!(self.word(i + 1), "second" | "2nd" | "other") && days::day(self.word(i + 2)).is_some() => (2, vec![i, i + 1]),
            // The days stand first.
            word => {
                let start = i + usize::from(word == "on");
                let (names, days) = self.day_names(start);
                let end = days.last()? + 1;
                if !matches!(self.word(end), "every" | "each") || !week(end + 2) {
                    return None;
                }
                let every = days::every_nth(self.word(end + 1))?;
                let on = days::weekly(&format!("{} every {every} weeks", days::join(names)))?;
                return Some((on, (i..end + 3).collect()));
            }
        };
        if i > 0 && self.word(i - 1) == "once" {
            used.insert(0, i - 1);
        }
        let mut at = used[used.len() - 1] + 1;
        if self.word(at) == "on" && days::day(self.word(at + 1)).is_some() {
            used.push(at);
            at += 1;
        }
        let (names, days) = self.day_names(at);
        used.extend(days);
        let names = if names.is_empty() { "mon".into() } else { days::join(names) };
        Some((days::weekly(&format!("{names} every {every} weeks"))?, used))
    }

    /// "on the 1st and the 15th", "every first Monday", "at the end of each month", "monthly".
    fn month(&self, i: usize) -> Found<String> {
        let is_day = |at: usize| days::day(self.word(at)).is_some();
        let count = |at: usize| self.word(at) == "last" || days::ordinal(self.word(at)).is_some();
        let (mut days, mut end, mut each_month) = (Vec::new(), i, false);
        let mut at = i;
        while at < self.tokens.len() {
            let before = if at == i { "" } else { self.word(at - 1) };
            match self.word(at) {
                // "each month, first list the open items" does not count days.
                word if count(at) && (matches!(before, "" | "on" | "the" | "and" | "&" | "day" | "every" | "each") || end == at && !days.is_empty() && self.ends(at - 1)) => {
                    let named = self.word(at + 1) == "day" || is_day(at + 1);
                    days.push(if named { format!("{word} {}", self.word(at + 1)) } else { word.to_owned() });
                    at += usize::from(named);
                    end = at + 1;
                }
                "month" if matches!(before, "each" | "every" | "a") || matches!(before, "the" | "of") && !days.is_empty() => {
                    (each_month, end) = (true, at + 1);
                }
                "monthly" if i == 0 || at + 1 == self.tokens.len() || matches!(self.word(at + 1), "on" | "at") => (each_month, end) = (true, at + 1),
                "end" if self.word(at + 1) == "of" => days.push("last day".into()),
                "start" | "beginning" if self.word(at + 1) == "of" => days.push("1".into()),
                "at" if at == i && matches!(self.word(at + 1), "the" | "end") => {}
                "once" if self.word(at + 1) == "a" && self.word(at + 2) == "month" => {}
                "a" if before == "once" => {}
                "on" | "the" | "and" | "&" | "day" | "of" | "in" | "every" | "each" => {}
                _ => break,
            }
            at += 1;
        }
        let lead = self.word(i);
        // "At 9 on the first Monday": the 9 is a time.
        let hour = i > 0 && days::ordinal(lead).is_some_and(|(_, word)| !word);
        if end == i || hour || lead == "day" && days.is_empty() || matches!(lead, "and" | "&" | "of" | "in" | "a" | "month") || i > 0 && self.word(i - 1) == "of" {
            return None;
        }
        // Without "each month" it takes several days of a month, or "every first Monday". "Every
        // second Monday" is every two weeks.
        let clear = days.iter().all(|day| day.contains(' ') || day.ends_with(char::is_alphabetic) && day.starts_with(char::is_numeric));
        let several = days.len() > 1 && matches!(lead, "on" | "every" | "each");
        let every_first = matches!(lead, "every" | "each") && is_day(i + 2) && !matches!(self.word(i + 1), "second" | "2nd");
        if !each_month && !(clear && (several || every_first)) {
            return None;
        }
        // "list what each month cost"
        if days.is_empty() && i > 0 && end < self.tokens.len() && !self.ends(end - 1) && !matches!(self.word(end), "on" | "at") {
            return None;
        }
        let on = if days.is_empty() { "1".into() } else { days.join(",") };
        Some((days::monthly(&on)?, (i..end).collect()))
    }

    /// Weekday names, `tomorrow` or a date.
    fn day_or_date(&self, today: NaiveDate) -> Found<(ScheduleKind, String)> {
        for i in 0..self.tokens.len() {
            let mut used = vec![i];
            let lead = self.word(i);
            let mut at = i + 1;
            // "weekly" is a schedule at either end of the sentence or before a day.
            let weekly = lead == "weekly"
                && (i == 0 || at == self.tokens.len() || matches!(self.word(at), "on" | "at") || days::day(self.word(at)).is_some());
            let every = weekly || matches!(lead, "every" | "each");
            if matches!(lead, "every" | "each") && self.word(at) == "week" {
                used.push(at);
                at += 1;
            }
            if used.len() > 1 || weekly {
                if self.word(at) == "on" {
                    used.push(at);
                    at += 1;
                }
            } else if !every && lead != "on" {
                at = i;
                used.clear();
            }
            let (names, places) = self.day_names(at);
            let plural = places.iter().any(|&at| self.word(at).ends_with("days"));
            used.extend(places);
            if !names.is_empty() && (every || plural || names.len() > 1 && lead == "on") {
                return Some(((ScheduleKind::Weekly, days::join(names)), used));
            }
            if let ([day], "on") = (names.as_slice(), lead) {
                // "on Friday" means the coming one.
                let ahead = (*day as i64 - i64::from(today.weekday().num_days_from_monday()) - 1).rem_euclid(7) + 1;
                return Some(((ScheduleKind::Once, (today + Duration::days(ahead)).to_string()), used));
            }
            if every && used.len() > 1 || weekly {
                return Some(((ScheduleKind::Weekly, "mon".into()), used));
            }
            let single = match lead {
                "today" | "tonight" => Some(today),
                "tomorrow" => Some(today + Duration::days(1)),
                other => days::date(other),
            };
            if let Some(on) = single {
                let from = if i > 0 && self.word(i - 1) == "on" { i - 1 } else { i };
                return Some(((ScheduleKind::Once, on.to_string()), (from..=i).collect()));
            }
        }
        None
    }

    /// A rhythm that no schedule has: "every 90 minutes", "every second month", "three times a day".
    fn unknown(&self) -> Option<(usize, usize)> {
        const UNITS: [&str; 9] = ["second", "minute", "min", "hour", "day", "week", "month", "quarter", "year"];
        let unit = |at: usize| UNITS.contains(&self.word(at).trim_end_matches('s'));
        let number = |at: usize| days::every_nth(self.word(at)).is_some() || self.word(at).parse::<f32>().is_ok();
        let per = |at: usize| matches!(self.word(at), "a" | "per" | "each" | "every");
        (0..self.tokens.len()).find_map(|i| {
            let hours = || self.hours().is_some_and(|(_, used)| used[0] == i);
            let known = || self.weeks(i).is_some() || self.month(i).is_some() || hours();
            let alone = i == 0 || i + 1 == self.tokens.len() || matches!(self.word(i + 1), "on" | "at");
            let last = match self.word(i) {
                "every" | "each" if number(i + 1) && unit(i + 2) && !known() => i + 2,
                "every" | "each" if self.word(i + 1) == "half" => i + 2 + usize::from(self.word(i + 2) == "an"),
                "every" | "each" if matches!(self.word(i + 1), "minute" | "quarter" | "year") => i + 1,
                "quarterly" | "yearly" | "annually" if alone => i,
                "twice" if per(i + 1) && unit(i + 2) && self.word(i + 2) != "day" => i + 2,
                _ if number(i) && self.word(i + 1) == "times" && per(i + 2) && unit(i + 3) => i + 3,
                // "on the first working day of each month"
                "of" if per(i + 1) && unit(i + 2) && !(0..i).any(|at| self.month(at).is_some_and(|(_, used)| used.contains(&i))) => {
                    let first = (i.saturating_sub(6)..i).rev().find(|&at| matches!(self.word(at), "on" | "at" | "by" | "every"))?;
                    return Some((first, i + 2));
                }
                _ => return None,
            };
            Some((i, last))
        })
    }

    /// Where a limit ends that stands right after the schedule: "every Monday except holidays".
    fn limit(&self, used: &[usize]) -> Option<usize> {
        const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
        let time = |at: usize| parse_time_at(&self.tokens, at, false).is_some();
        let start = |at: usize| {
            let word = self.word(at);
            days::day(word).is_some() || days::ordinal(word).is_some() || days::date(word).is_some() || matches!(word, "next" | "tomorrow")
                || word.len() >= 3 && MONTHS.contains(&word.get(..3).unwrap_or(""))
        };
        let rhythm = |at: usize| {
            matches!(self.word(at), "day" | "weekday" | "weekdays" | "week" | "month" | "morning" | "evening" | "night") || days::day(self.word(at)).is_some()
        };
        let at = used.iter().map(|at| at + 1).find(|&at| {
            let next = at + 1;
            !used.contains(&at) && match self.word(at) {
                "except" | "excluding" | "besides" | "unless" | "until" | "till" | "between" => true,
                "starting" | "beginning" => start(next) || matches!(self.word(next), "on" | "in" | "at" | "from" | "this"),
                "but" => matches!(self.word(next), "not" | "only" | "never"),
                "from" => start(next),
                "of" => matches!(self.word(next), "each" | "every" | "the") && self.word(next + 1) == "month",
                "and" => time(next) || self.word(next) == "at" || rhythm(next) || matches!(self.word(next), "every" | "each" | "on") && rhythm(next + 1),
                _ => false,
            }
        })?;
        Some((at..at + 5).find(|&end| self.ends(end) || self.word(end + 1) == "at").unwrap_or(at + 4))
    }

    /// "if today is not the first Monday", "only on the 15th".
    fn condition(&self) -> Option<(usize, usize)> {
        let day = |at: usize| {
            let (word, next) = (self.word(at), self.word(at + 1));
            days::day(word).is_some()
                || matches!(word, "weekday" | "weekdays" | "weekend" | "weekends" | "holiday" | "holidays")
                || days::ordinal(word).is_some_and(|(_, suffix)| suffix && word.starts_with(char::is_numeric))
                || (matches!(word, "last" | "odd" | "even") || days::ordinal(word).is_some())
                    && (days::day(next).is_some() || matches!(next, "day" | "week" | "weekday" | "working" | "business"))
        };
        // The day has to follow within a few words of the same clause.
        let names_day = |from: usize| (from..from + 6).take_while(|&at| at == from || !self.ends(at - 1)).filter(|&at| day(at)).max();
        (0..self.tokens.len()).find_map(|i| {
            let next = |at: usize| self.word(i + at);
            let is = |at: usize| matches!(next(at), "is" | "isn't" | "isn’t" | "falls");
            let from = match self.word(i) {
                "if" | "unless" | "whether" | "when" if matches!(next(1), "today" | "it") && is(2) => i + 3,
                "if" | "unless" | "whether" | "when" if matches!(next(1), "it's" | "it’s" | "today's" | "today’s") => i + 2,
                "only" => i + (1..4).find(|&at| next(at) == "on")? + 1,
                "except" | "skip" if i == 0 => 1,
                _ => return None,
            };
            names_day(from).map(|last| (i, last))
        })
    }
}
