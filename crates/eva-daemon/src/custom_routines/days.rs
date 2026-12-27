//! When a routine that follows the clock runs. Two plain values say it, the same in the database,
//! in Chat, on the page and in the terminal:
//!
//! - `time` is one time of day, or several of the same day: `09:00,12:00,15:00`.
//! - `on` is the day. Weekly: `mon,thu`, or `mon every 2 weeks from 2026-12-21`. Monthly: `1,15`,
//!   `last day`, `first mon` or `last fri`. Once: `2026-12-24`.

use super::{format_local_rfc3339, is_weekday, make_slot_key, parse_hhmm, parse_word_number, RoutineClock, RoutineSchedule, ScheduleKind};
use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, Utc, Weekday};

const DAYS: [(&str, &str, Weekday); 7] = [
    ("mon", "Monday", Weekday::Mon),
    ("tue", "Tuesday", Weekday::Tue),
    ("wed", "Wednesday", Weekday::Wed),
    ("thu", "Thursday", Weekday::Thu),
    ("fri", "Friday", Weekday::Fri),
    ("sat", "Saturday", Weekday::Sat),
    ("sun", "Sunday", Weekday::Sun),
];
const NTH: [&str; 4] = ["first", "second", "third", "fourth"];
/// The longest wait between two weeks of a weekly routine.
pub(super) const MAX_WEEKS: i64 = 12;
/// How far back the last time of a schedule can lie, and how far ahead the next three are looked for.
const BACK: i64 = MAX_WEEKS * 7;
const AHEAD: i64 = BACK * 4;

/// `mon`, `Mondays`, `thurs` and so on, as a position in the week.
pub(super) fn day(word: &str) -> Option<usize> {
    let w = word.trim().to_ascii_lowercase();
    let w = w.strip_suffix('s').filter(|w| w.ends_with("day")).unwrap_or(&w);
    DAYS.iter().position(|(short, long, _)| {
        w == *short || w.eq_ignore_ascii_case(long) || matches!((w, *short), ("tues", "tue") | ("thur" | "thurs", "thu"))
    })
}

pub(super) fn join(mut days: Vec<usize>) -> String {
    days.sort_unstable();
    days.dedup();
    days.into_iter().map(|d| DAYS[d].0).collect::<Vec<_>>().join(",")
}

/// `Monday, Tuesday and Friday`.
fn and(names: &[String]) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

/// The days of a weekly schedule. `from` is the first day it runs, from which the weeks count.
#[derive(Clone, Debug, PartialEq)]
struct Week {
    days: Vec<usize>,
    every: i64,
    from: Option<NaiveDate>,
}

/// `2` for `second`, `other`, `two` or `2`.
pub(super) fn every_nth(word: &str) -> Option<i64> {
    match word {
        "second" | "other" | "2nd" => Some(2),
        "a" | "an" => None,
        _ => parse_word_number(word).map(i64::from),
    }
}

fn monday(of: NaiveDate) -> NaiveDate {
    of - Duration::days(of.weekday().num_days_from_monday().into())
}

impl Week {
    fn read(raw: &str) -> Option<Self> {
        let raw = raw.to_ascii_lowercase();
        let words: Vec<&str> = raw.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()).collect();
        let word = |at: usize| words.get(at).copied().unwrap_or("");
        let week = |at: usize| matches!(word(at), "week" | "weeks");
        let mut read = Self { days: Vec::new(), every: 1, from: None };
        let mut at = 0;
        while at < words.len() {
            at += match word(at) {
                "and" | "on" => 1,
                "every" | "each" if week(at + 1) => 2,
                "every" | "each" if day(word(at + 1)).is_some() => 1,
                "every" | "each" => {
                    read.every = every_nth(word(at + 1))?;
                    if week(at + 2) { 3 } else { 2 }
                }
                "from" | "starting" => {
                    read.from = Some(date(word(at + 1))?);
                    2
                }
                name => {
                    read.days.push(day(name)?);
                    1
                }
            };
        }
        (!read.days.is_empty() && (1..=MAX_WEEKS).contains(&read.every)).then_some(read)
    }

    fn includes(&self, on: NaiveDate) -> bool {
        self.days.iter().any(|d| DAYS[*d].2 == on.weekday())
    }

    fn has(&self, on: NaiveDate) -> bool {
        let counted = |from| on >= from && (monday(on) - monday(from)).num_weeks() % self.every == 0;
        self.includes(on) && self.from.is_none_or(counted)
    }

    fn saved(self) -> String {
        let mut text = join(self.days);
        if self.every > 1 {
            text += &format!(" every {} weeks", self.every);
        }
        if let Some(from) = self.from {
            text += &format!(" from {from}");
        }
        text
    }

    fn words(mut self) -> String {
        self.days.sort_unstable();
        self.days.dedup();
        let names: Vec<String> = self.days.iter().map(|d| DAYS[*d].1.to_owned()).collect();
        match self.every {
            1 => format!("Every {}", and(&names)),
            weeks => format!("Every {weeks} weeks on {}", and(&names)),
        }
    }
}

/// One day of a month.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum InMonth {
    /// `1` to `31`. In a shorter month its last day stands for the ones it does not have.
    Date(u32),
    /// `0` for the first Monday, Tuesday and so on.
    Nth(usize, usize),
    LastOf(usize),
    Last,
}

fn last_day(of: NaiveDate) -> u32 {
    let next = NaiveDate::from_ymd_opt(of.year() + i32::from(of.month() == 12), of.month() % 12 + 1, 1);
    next.and_then(|first| first.pred_opt()).map_or(28, |last| last.day())
}

/// `15`, `15th`, `first`. The flag says that it is a word, which can stand before a weekday.
pub(super) fn ordinal(word: &str) -> Option<(u32, bool)> {
    if let Some(n) = NTH.iter().position(|name| *name == word) {
        return Some((n as u32 + 1, true));
    }
    let digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let n = digits.parse::<u32>().ok().filter(|n| (1..=31).contains(n))?;
    match &word[digits.len()..] {
        "" => Some((n, false)),
        "st" | "nd" | "rd" | "th" => Some((n, true)),
        _ => None,
    }
}

impl InMonth {
    /// Read `1,15`, `the 1st and the 15th`, `first and third Monday` or `last day`.
    fn read(raw: &str) -> Option<Vec<Self>> {
        let raw = raw.to_ascii_lowercase();
        let mut found = Vec::new();
        // A weekday also belongs to the counts before it: "first and third Monday".
        let mut weekday = None;
        for part in raw.replace(" and ", ",").replace('&', ",").split(',').rev() {
            let words: Vec<&str> = part.split_whitespace().filter(|w| !matches!(*w, "on" | "the" | "of" | "each" | "every" | "month")).collect();
            let (count, name) = match words[..] {
                [] => continue,
                [count] => (count, None),
                [count, name] => (count, Some(name)),
                _ => return None,
            };
            weekday = match name {
                Some("day") => None,
                Some(name) => Some(day(name)?),
                None => weekday,
            };
            found.push(match (count, weekday) {
                ("last", None) => Self::Last,
                ("last", Some(day)) => Self::LastOf(day),
                (count, day) => match (ordinal(count)?, day) {
                    ((n @ 1..=4, true), Some(day)) => Self::Nth(n as usize - 1, day),
                    ((_, true), Some(_)) => return None,
                    ((n, _), _) => Self::Date(n),
                },
            });
        }
        found.sort_unstable();
        found.dedup();
        (!found.is_empty()).then_some(found)
    }

    fn has(self, on: NaiveDate) -> bool {
        let weekday = on.weekday().num_days_from_monday() as usize;
        match self {
            Self::Date(n) => on.day() == n.min(last_day(on)),
            Self::Nth(n, day) => weekday == day && (on.day() as usize - 1) / 7 == n,
            Self::LastOf(day) => weekday == day && on.day() + 7 > last_day(on),
            Self::Last => on.day() == last_day(on),
        }
    }

    fn saved(self) -> String {
        match self {
            Self::Date(n) => n.to_string(),
            Self::Nth(n, day) => format!("{} {}", NTH[n], DAYS[day].0),
            Self::LastOf(day) => format!("last {}", DAYS[day].0),
            Self::Last => "last day".into(),
        }
    }

    fn words(days: &[Self]) -> String {
        let names: Vec<String> = days.iter().map(|day| match day {
            Self::Date(n) => {
                let end = match n {
                    1 | 21 | 31 => "st",
                    2 | 22 => "nd",
                    3 | 23 => "rd",
                    _ => "th",
                };
                format!("{n}{end}")
            }
            Self::Nth(n, day) => format!("{} {}", NTH[*n], DAYS[*day].1),
            Self::LastOf(day) => format!("last {}", DAYS[*day].1),
            Self::Last => "last day".into(),
        }).collect();
        let short = if days.iter().any(|day| matches!(day, Self::Date(29..))) { ", or the last day of a shorter month" } else { "" };
        format!("On the {} of each month{short}", and(&names))
    }
}

/// The days of a weekly schedule in the form that is saved.
pub(crate) fn weekly(raw: &str) -> Option<String> {
    Week::read(raw).map(Week::saved)
}

/// The days of a monthly schedule in the form that is saved.
pub(crate) fn monthly(raw: &str) -> Option<String> {
    InMonth::read(raw).map(|days| days.into_iter().map(InMonth::saved).collect::<Vec<_>>().join(","))
}

pub(crate) fn date(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok()
}

/// One or several times of day in the form that is saved.
pub(crate) fn times(raw: &str) -> Option<String> {
    let times: Option<Vec<String>> = raw.split(',').map(|time| parse_hhmm(time).map(|(_, _, time)| time)).collect();
    let mut times = times?;
    times.sort_unstable();
    times.dedup();
    Some(times.join(","))
}

/// Every few hours from one time of day to another, as single times: `09:00,12:00,15:00,18:00`.
pub(super) fn between(first: (u32, u32), last: (u32, u32), hours: u32) -> Option<String> {
    let (from, to) = (first.0 * 60 + first.1, last.0 * 60 + last.1);
    let times: Vec<String> = (from..=to).step_by(hours.max(1) as usize * 60).map(|at| format!("{:02}:{:02}", at / 60, at % 60)).collect();
    (!times.is_empty()).then(|| times.join(","))
}

/// The same for `09:00-18:00`.
pub(crate) fn window(raw: &str, hours: u32) -> Option<String> {
    let (first, last) = raw.split_once(['-', '–'])?;
    let ((hour, minute, _), (last_hour, last_minute, _)) = (parse_hhmm(first)?, parse_hhmm(last)?);
    between((hour, minute), (last_hour, last_minute), hours)
}

fn clock_times(schedule: &RoutineSchedule) -> Vec<(u32, u32)> {
    let times = schedule.time.as_deref().unwrap_or("").split(',').filter_map(parse_hhmm);
    times.map(|(hour, minute, _)| (hour, minute)).collect()
}

/// Which days a schedule with a time of day includes.
fn included(schedule: &RoutineSchedule) -> Box<dyn Fn(NaiveDate) -> bool> {
    let on = schedule.on.as_deref().unwrap_or("");
    match schedule.kind {
        ScheduleKind::Daily => Box::new(|_| true),
        ScheduleKind::Weekdays => Box::new(is_weekday),
        ScheduleKind::Weekly => {
            let week = Week::read(on);
            Box::new(move |day| week.as_ref().is_some_and(|week| week.has(day)))
        }
        ScheduleKind::Monthly => {
            let days = InMonth::read(on).unwrap_or_default();
            Box::new(move |day| days.iter().any(|d| d.has(day)))
        }
        ScheduleKind::Once => {
            let on = date(on);
            Box::new(move |day| on == Some(day))
        }
        _ => Box::new(|_| false),
    }
}

/// A time at which a schedule starts its routine, and the name under which its run is kept.
pub(super) type Slot = (DateTime<FixedOffset>, String);

/// The last time that has come.
pub(super) fn latest(clock: &dyn RoutineClock, schedule: &RoutineSchedule) -> Option<Slot> {
    let (now, today) = (clock.now_utc(), clock.now_local().date_naive());
    let (times, included) = (clock_times(schedule), included(schedule));
    let once = schedule.on.as_deref().and_then(date).filter(|_| schedule.kind == ScheduleKind::Once);
    let days = once.map_or_else(|| (0..=BACK).map(|back| today - Duration::days(back)).collect(), |day| vec![day]);
    days.into_iter().filter(|day| included(*day)).find_map(|day| {
        times.iter().rev().find_map(|&(hour, minute)| {
            let at = clock.resolve_local(day, hour, minute);
            (at <= now).then(|| (at, make_slot_key(day, hour, minute)))
        })
    })
}

/// The next times, first to last. Two times that a clock change makes one are one.
pub(super) fn next(clock: &dyn RoutineClock, schedule: &RoutineSchedule, count: usize) -> Vec<Slot> {
    let (now, today) = (clock.now_utc(), clock.now_local().date_naive());
    let (times, included) = (clock_times(schedule), included(schedule));
    let first = schedule.on.as_deref().and_then(date).filter(|_| schedule.kind == ScheduleKind::Once).unwrap_or(today);
    let mut found: Vec<Slot> = Vec::new();
    for day in (0..=AHEAD).map(|ahead| first + Duration::days(ahead)).filter(|day| included(*day)) {
        for &(hour, minute) in &times {
            let at = clock.resolve_local(day, hour, minute);
            if at > now && found.last().is_none_or(|(before, _)| at > *before) {
                found.push((at, make_slot_key(day, hour, minute)));
            }
            if found.len() >= count {
                return found;
            }
        }
    }
    found
}

/// The next three times of a schedule, for a person to check. `last_start` is when a routine that
/// runs every few hours began last.
pub(crate) fn upcoming(schedule: &RoutineSchedule, last_start: Option<DateTime<Utc>>, clock: &dyn RoutineClock) -> Vec<String> {
    if let (ScheduleKind::EveryHours, Some(hours)) = (schedule.kind, schedule.hours) {
        let (now, step) = (clock.now_utc(), Duration::hours(hours.into()));
        let first = (last_start.unwrap_or(now) + step).max(now);
        return (0..3).map(|n| format_local_rfc3339(clock.local(first + step * n))).collect();
    }
    next(clock, schedule, 3).into_iter().map(|(at, _)| format_local_rfc3339(at)).collect()
}

/// Give a schedule of every few weeks the day it counts from: the next one with a time ahead. A
/// change of the days or the time stays in the weeks that `before` has.
pub(crate) fn settle(schedule: &mut RoutineSchedule, before: Option<&RoutineSchedule>, clock: &dyn RoutineClock) {
    let read = |s: &RoutineSchedule| s.on.as_deref().filter(|_| s.kind == ScheduleKind::Weekly).and_then(Week::read);
    let Some(mut week) = read(schedule).filter(|week| week.every > 1) else { return };
    let kept = before.and_then(read).filter(|old| old.every == week.every).and_then(|old| old.from).map(monday);
    let from = week.from.or(kept).unwrap_or_else(|| {
        let each = Week { every: 1, ..week.clone() };
        let first = next(clock, &RoutineSchedule { on: Some(each.saved()), ..schedule.clone() }, 1);
        first.first().map_or_else(|| clock.now_local(), |(at, _)| *at).date_naive()
    });
    week.from = (0..7).map(|ahead| from + Duration::days(ahead)).find(|day| week.includes(*day));
    schedule.on = Some(week.saved());
}

/// A one-time schedule has to be in the future when it is saved.
pub(crate) fn still_ahead(schedule: &RoutineSchedule, clock: &dyn RoutineClock) -> Result<(), String> {
    if schedule.kind == ScheduleKind::Once && next(clock, schedule, 1).is_empty() {
        return Err("Choose a date and time that has not passed yet.".into());
    }
    Ok(())
}

/// `at 09:00 and 17:00`, or `every 3 hours from 09:00 to 18:00` when they are that regular.
fn time_words(schedule: &RoutineSchedule) -> String {
    let times = clock_times(schedule);
    let text = |&(hour, minute): &(u32, u32)| format!("{hour:02}:{minute:02}");
    let step = |pair: &[(u32, u32)]| (pair[1].0 * 60 + pair[1].1) - (pair[0].0 * 60 + pair[0].1);
    if let [first, second, .., last] = &times[..] {
        let apart = step(&[*first, *second]);
        if apart % 60 == 0 && times.windows(2).all(|pair| step(pair) == apart) {
            let often = if apart == 60 { "every hour".into() } else { format!("every {} hours", apart / 60) };
            return format!("{often} from {} to {}", text(first), text(last));
        }
    }
    format!("at {}", and(&times.iter().map(text).collect::<Vec<_>>()))
}

/// One sentence for a schedule that follows the clock, such as `On the first Monday of each month
/// at 09:00`. Everything that shows or tells a schedule uses it.
pub(crate) fn words(schedule: &RoutineSchedule) -> Option<String> {
    let on = schedule.on.as_deref().unwrap_or("");
    let days = match schedule.kind {
        ScheduleKind::EveryHours => {
            return Some(match schedule.hours.unwrap_or(1) {
                1 => "Every hour".into(),
                hours => format!("Every {hours} hours"),
            })
        }
        ScheduleKind::Daily => "Every day".into(),
        ScheduleKind::Weekdays => "Weekdays".into(),
        ScheduleKind::Weekly => Week::read(on).map_or_else(|| "Every week".into(), Week::words),
        ScheduleKind::Monthly => InMonth::words(&InMonth::read(on)?),
        ScheduleKind::Once => format!("Once on {on}"),
        _ => return None,
    };
    let time = time_words(schedule);
    let gap = if time.starts_with("every") || days.contains(", or") { ", " } else { " " };
    Some(days + gap + &time)
}
