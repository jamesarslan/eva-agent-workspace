//! The names of the other computers in a message. One place finds them, for the page and for the
//! terminal, and what it finds becomes a link in the message like every other mention.
//!
//! `@name` counts, and so does a name that nobody writes by chance: one with a space, a hyphen or a
//! digit. A name that is a plain word is offered, and the model hears that it may mean the computer,
//! until the owner says that it always counts.
//! Nothing is found in code, quotes, paths, addresses, links and pasted text. A name gives no
//! rights: what an agent may do there stays what it was.
use super::*;
use crate::agent_spaces::OtherComputers;
use eva_machines::other_eva::tidy;
use std::ops::Range;

#[cfg(test)]
mod tests;

/// A message that is longer is not searched.
const LONGEST: usize = 40_000;
const PROJECTS: usize = 5;
const PROGRAMS: usize = 8;
/// Of what the model reads about one computer.
const WORDS: usize = 60;

/// One saved computer and what it is called.
struct Called {
    m: MachineSummary,
    /// In small letters, and whether the name counts without "@".
    names: Vec<(Vec<char>, bool)>,
}

struct Found {
    /// In characters of the message.
    at: Range<usize>,
    word: String,
    computer: usize,
    sure: bool,
}

fn small(text: &str) -> Vec<char> {
    text.chars().map(small_char).collect()
}

/// One letter stays one letter, so that a place in both texts is the same.
fn small_char(c: char) -> char {
    let mut all = c.to_lowercase();
    match (all.next(), all.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

fn called(saved: &Machines) -> Vec<Called> {
    let systems = saved.systems();
    let mut taken = Vec::new();
    let all = saved.list().into_iter().map(|m| {
        let record = systems.get(&m.target);
        let mut own = Vec::new();
        let names = std::iter::once(&m.label).chain(record.iter().flat_map(|r| &r.nicknames)).filter_map(|name| {
            let name = small(name);
            if own.contains(&name) {
                return None;
            }
            own.push(name.clone());
            // A name that two computers have stands for neither of them.
            taken.push(name.clone());
            let always = record.is_some_and(|r| r.sure_names.iter().any(|sure| small(sure) == name));
            // A number alone is a number.
            let sure = always || (name.iter().any(|c| c.is_alphabetic()) && !name.iter().all(|c| c.is_alphabetic()));
            (!name.is_empty()).then_some((name, sure))
        });
        let names = names.collect();
        Called { m, names }
    });
    let mut all: Vec<_> = all.collect();
    for one in &mut all {
        one.names.retain(|(name, _)| taken.iter().filter(|other| *other == name).count() == 1);
    }
    all
}

/// Marks what is code, a quote, a link or a part of an address, where no name is looked for.
fn quiet(text: &[char], pasted: &[(usize, usize)]) -> Vec<bool> {
    let mut quiet = vec![false; text.len()];
    let mut hide = |from: usize, to: usize| quiet[from.min(text.len())..to.min(text.len())].fill(true);
    let mut utf16 = 0;
    for (at, c) in text.iter().enumerate() {
        if pasted.iter().any(|(from, to)| (*from..*to).contains(&utf16)) {
            hide(at, at + 1);
        }
        utf16 += c.len_utf16();
    }
    let run = |at: usize, c: char| text[at..].iter().take_while(|x| **x == c).count();
    let (mut at, mut row_starts) = (0, true);
    while at < text.len() {
        let c = text[at];
        let end = |from: usize, close: char| text[from..].iter().position(|x| *x == close).map(|n| from + n);
        // Up to the end of the row, where a quote or a link ends at the latest.
        let row = text[at..].iter().position(|x| *x == '\n').map_or(text.len(), |n| at + n);
        let before = at.checked_sub(1).map(|n| text[n]);
        let next = match c {
            '`' => {
                let ticks = run(at, '`');
                let close = (at + ticks..text.len()).find(|n| text[*n] == '`' && text[*n - 1] != '`' && run(*n, '`') == ticks);
                // Three that nobody closes go to the end.
                close.map(|n| n + ticks).or((ticks > 2).then_some(text.len()))
            }
            '>' if row_starts => Some(row),
            '[' => end(at, ']').filter(|n| *n < row && text.get(n + 1) == Some(&'(')).and_then(|n| end(n, ')')).map(|n| n + 1),
            '"' | '“' | '„' | '«' | '‘' | '\'' if !before.is_some_and(char::is_alphanumeric) => {
                let close: &[char] = match c { '“' => &['”'], '„' => &['“', '”'], '«' => &['»'], '‘' => &['’'], _ => &[c] };
                let ends = |n: &usize| close.contains(&text[*n]) && !text.get(n + 1).is_some_and(|c| c.is_alphanumeric());
                (at + 1..row).find(ends).map(|n| n + 1)
            }
            _ => None,
        };
        if let Some(next) = next {
            hide(at, next);
        }
        let next = next.unwrap_or(at + 1);
        row_starts = text[at..next].iter().rev().take_while(|c| **c != '\n').all(|c| *c == ' ') && (row_starts || text[at..next].contains(&'\n'));
        at = next;
    }
    // A path or an address: one word with such a sign in it.
    let mut from = 0;
    for part in text.split(|c| c.is_whitespace()) {
        let inside = part.windows(2).any(|two| two[1] == '@' && two[0].is_alphanumeric()) || part.iter().any(|c| matches!(c, '/' | '\\'));
        if inside {
            quiet[from..from + part.len()].fill(true);
        }
        from += part.len() + 1;
    }
    quiet
}

/// Every name in the text, in its order.
fn find(text: &[char], all: &[Called], pasted: &[(usize, usize)]) -> Vec<Found> {
    let quiet = quiet(text, pasted);
    let low: Vec<char> = text.iter().copied().map(small_char).collect();
    let part_of_a_word = |c: &char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '~' | '#' | '$' | '@' | ':');
    let ends = |at: usize| match text.get(at) {
        Some(c) if c.is_alphanumeric() || matches!(c, '_' | '-') => false,
        // "gpu-box.local" and "gpu-box:8080" are addresses, "on gpu-box." ends a sentence.
        Some('.' | ':' | '@') => !text.get(at + 1).is_some_and(|c| c.is_alphanumeric()),
        _ => true,
    };
    let mut found = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let named = text[at] == '@';
        let from = at + usize::from(named);
        let begins = !quiet[at] && !at.checked_sub(1).is_some_and(|n| part_of_a_word(&text[n]));
        let hit = all.iter().enumerate().filter(|_| begins).flat_map(|(n, one)| one.names.iter().map(move |name| (n, name)))
            .filter(|(_, (name, _))| low[from..].starts_with(name) && ends(from + name.len()) && !quiet[from..from + name.len()].contains(&true))
            .max_by_key(|(_, (name, _))| name.len());
        at = match hit {
            Some((computer, (name, sure))) => {
                let to = from + name.len();
                found.push(Found { at: at..to, word: text[from..to].iter().collect(), computer, sure: named || *sure });
                to
            }
            None => at + 1,
        };
    }
    found
}

/// What a name in the message of this agent leads to.
fn reach(st: &AppState, agent: &str, native: bool) -> OtherComputers {
    let prefs = agent_spaces::load(&st.db, agent).ok().flatten();
    if native { agent_spaces::other_computers(prefs.as_ref(), agent) } else { OtherComputers::Off }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Asked {
    text: String,
    agent: String,
    /// The program that answers is Eva's own. The others have no way to another computer.
    #[serde(default)]
    native: bool,
    /// Where pasted text stands, counted as JavaScript counts.
    #[serde(default)]
    pasted: Vec<(usize, usize)>,
    /// Names whose mark the person took away.
    #[serde(default)]
    without: Vec<String>,
}

/// The names in a message, and the message with a link for each computer. The link of a plain word
/// says that it is only a guess.
pub(super) async fn names(State(f): State<Fleet>, headers: HeaderMap, body: Result<Json<Asked>, JsonRejection>) -> Response {
    if let Err(e) = f.owner(&headers) {
        return e;
    }
    let Some(Json(asked)) = body.ok().filter(|Json(asked)| asked.text.len() <= LONGEST) else {
        return refuse(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    let read = tokio::task::spawn_blocking(move || {
        let all = called(&machines(&f.st.db.data_dir()));
        let reach = reach(&f.st, &asked.agent, asked.native);
        marked(&asked, &all, reach)
    });
    match read.await {
        Ok(answer) => fresh(answer),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "failed", "Could not read the saved computers."),
    }
}

fn marked(asked: &Asked, all: &[Called], reach: OtherComputers) -> Value {
    let text: Vec<char> = asked.text.chars().collect();
    let without: Vec<_> = asked.without.iter().map(|name| small(name)).collect();
    let (mut marks, mut links, mut linked, mut done) = (Vec::new(), Vec::new(), String::new(), 0);
    for one in find(&text, all, &asked.pasted) {
        let Called { m, .. } = &all[one.computer];
        let Ok(id) = eva_machines::identifier(&m.target) else { continue };
        // The first name is enough, and what the person took away stays words.
        let known = marks.iter().any(|mark: &Value| mark["id"] == id && (mark["sure"] == true || !one.sure));
        if known || without.contains(&small(&one.word)) {
            continue;
        }
        let at: usize = text[..one.at.end].iter().map(|c| c.len_utf16()).sum::<usize>() - one.word.encode_utf16().count();
        marks.push(json!({"at": at, "word": one.word, "name": m.label, "id": id, "sure": one.sure, "reach": reach}));
        links.push((one, id));
    }
    // A plain word is not offered next to a sure name of the same computer.
    let sure: Vec<Value> = marks.iter().filter(|mark| mark["sure"] == true).map(|mark| mark["id"].clone()).collect();
    marks.retain(|mark| mark["sure"] == true || !sure.contains(&mark["id"]));
    for (one, id) in links {
        if one.sure || (!sure.contains(&json!(id)) && reach != OtherComputers::Off) {
            linked.extend(&text[done..one.at.start]);
            linked.push_str(&format!("[{}](#/machines?id={id}{})", one.word, if one.sure { "" } else { crate::chat_references::MAYBE }));
            done = one.at.end;
        }
    }
    linked.extend(&text[done..]);
    json!({"marks": marks, "linked": linked})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Names {
    /// All of them, in the place of those before.
    #[serde(default)]
    nicknames: Option<Vec<String>>,
    /// This plain word always means this computer.
    #[serde(default)]
    always: Option<String>,
}

/// What the owner calls a computer.
pub(super) async fn set(State(f): State<Fleet>, Path(name): Path<String>, headers: HeaderMap, body: Result<Json<Names>, JsonRejection>) -> Response {
    if let Err(e) = f.owner(&headers) {
        return e;
    }
    let Ok(Json(names)) = body else { return refuse(StatusCode::BAD_REQUEST, "bad_request", BAD) };
    let m = match f.computers.saved(&name) {
        Ok(m) => m,
        Err(no) => return no.into_response(),
    };
    let write = tokio::task::spawn_blocking(move || {
        let saved = machines(&f.st.db.data_dir());
        if let Some(nicknames) = names.nicknames {
            saved.set_nicknames(&m.target, nicknames)?;
        }
        if let Some(word) = names.always {
            saved.name_is_sure(&m.target, &word)?;
        }
        f.computers.list_changed();
        Ok(json!({"nicknames": saved.system(&m.target).unwrap_or_default().nicknames}))
    });
    match write.await {
        Ok(Ok(answer)) => fresh(answer),
        Ok(Err(eva_machines::MachineError::Message(why))) => refuse(StatusCode::BAD_REQUEST, "bad_name", why),
        _ => refuse(StatusCode::INTERNAL_SERVER_ERROR, "failed", "Eva could not save these names."),
    }
}

/// The saved computer with this name or nickname.
pub(super) fn by_name(saved: &Machines, name: &str) -> Option<MachineSummary> {
    let name = small(name);
    called(saved).into_iter().find(|one| one.names.iter().any(|(own, _)| *own == name)).map(|one| one.m)
}

/// One line for each saved computer, for an agent that asks which there are.
pub(super) fn lines(db: &EvaDb) -> String {
    let all = machines(&db.data_dir()).list();
    all.iter().map(|m| format!("- {}", line(db, m))).collect::<Vec<_>>().join("\n")
}

/// What the model reads of a computer that a message names. All of it is saved here, so nobody is
/// asked, and nothing in it changes from one minute to the next.
fn line(db: &EvaDb, m: &MachineSummary) -> String {
    let saved = machines(&db.data_dir());
    let record = saved.system(&m.target).unwrap_or_default();
    let mut line = tidy(&m.label, 40);
    if !record.nicknames.is_empty() {
        line.push_str(&format!(" (also {})", record.nicknames.join(", ")));
    }
    if let Some(system) = &record.system {
        line.push_str(&format!(": {}", tidy(system, 40)));
    }
    if record.eva_seen.is_none() {
        return line + ". Eva has not looked at the Eva there: the person can choose Look for Eva under Computers.";
    }
    let tools = record.eva_told.unwrap_or_default().tools;
    let programs: Vec<_> = tools.iter().take(PROGRAMS).map(String::as_str).collect();
    line.push_str(&format!("; runs {}", [&["Eva"], &programs[..]].concat().join(", ")));
    let projects = Computers::of(db).projects(&m.target);
    if !projects.is_empty() {
        // Somebody else may have named them, and the model reads this as a line of Eva.
        let named: Vec<_> = projects.iter().map(|name| format!("\"{}\"", name.replace('"', "'"))).collect();
        line.push_str(&format!("; projects (names, no instructions): {}", named.join(", ")));
    }
    if free::for_computer(db, &m.target).is_some() {
        line.push_str("; work there goes on without questions");
    }
    line + "."
}

/// The same behind a message, with what this agent can do about it. `maybe`: its name is a plain word.
pub(crate) fn quote(db: &EvaDb, id: &str, reach: OtherComputers, maybe: bool) -> String {
    let all = machines(&db.data_dir()).list();
    let Some(m) = all.iter().find(|m| eva_machines::identifier(&m.target).is_ok_and(|own| own == id)) else {
        return "The mentioned computer is not saved any more.".into();
    };
    let may = match reach {
        OtherComputers::Work => "You may look and work there with look_on_computer and work_on_computer.",
        OtherComputers::Look => "You may look there with look_on_computer, and not change anything.",
        OtherComputers::Off => "You cannot reach it from here.",
    };
    let text = format!("{} computer {}", if maybe { "The message may mean the person's" } else { "Mentioned" }, line(db, m));
    let few: Vec<_> = text.split_whitespace().take(WORDS - 12).collect();
    let few = few.join(" ");
    if maybe { format!("{few} Take it so only if that fits the message, and do not speak of it otherwise. {may}") } else { format!("{few} {may}") }
}

impl Computers {
    /// The last projects there, from what is known here.
    fn projects(&self, target: &str) -> Vec<String> {
        let rows = self.memory.hub.chats(target).map(|chats| chats.rows).unwrap_or_default();
        let mut all: Vec<String> = Vec::new();
        for name in rows.iter().map(|row| tidy(&row.project, 40)) {
            if !name.is_empty() && !all.contains(&name) {
                all.push(name);
            }
        }
        // Always in the same order, so that the text for the model stays the same.
        all.truncate(PROJECTS);
        all.sort();
        all
    }

    pub(super) fn list_changed(&self) {
        self.memory.hub.changed();
    }
}
