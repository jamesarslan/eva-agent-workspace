//! The sessions of all programs as one list, page by page. The sessions page, `eva history` and
//! another Eva of the same owner ask here.
use std::collections::VecDeque;
use std::thread;

use crate::paths::{folder_key, last_part};
use crate::readers::Start;
use crate::saved::{newest_of_each, saved, Saved};
use crate::turns::walk;
use crate::types::{StoreKind, StoreLocation};
use crate::{is_row_id, running, Env, SessionError, SessionSummary, Turn};

/// What to look for. Nothing set means every session of this user. A folder, a project and words
/// are looked for in the newest [`SCAN`](crate::SCAN) sessions of each program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Find {
    pub folder: Option<String>,
    /// The last part of a folder. The session may have run in any folder with this name.
    pub project: Option<String>,
    /// Each of them is in the title, the folder or the first message.
    pub words: Option<String>,
    pub harness: Option<String>,
    /// The `next` of the page before.
    pub before: Option<String>,
    pub limit: usize,
}

/// One session with the folder it ran in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub session: SessionSummary,
    pub folder: String,
    /// Its program still has it open, so nobody else may write to it.
    pub running: bool,
}

impl Found {
    /// The last part of its folder.
    pub fn project(&self) -> &str {
        last_part(&self.folder)
    }

    /// Whether Eva can go on with it in Work.
    pub fn can_continue(&self) -> bool {
        matches!(self.session.harness.as_str(), "OMP" | "Claude Code" | "Codex")
            && self.session.store == StoreKind::Account
            && !self.session.session.is_empty()
            && !self.running
            && std::path::Path::new(&self.folder).is_dir()
    }
}

/// The newest sessions first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub sessions: Vec<Found>,
    /// Where the next page starts, when there is one.
    pub next: Option<String>,
}

/// Some turns of one session, in the order they were said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub turns: Vec<Turn>,
    /// The place of the first one in the whole session, from 0. Ask for the turns before it next.
    pub first: usize,
}

/// What [`Find`] asks of one session, made ready once.
struct Wanted {
    folder: Option<(String, Option<String>)>,
    project: Option<String>,
    words: Vec<String>,
}

impl Wanted {
    fn new(find: &Find) -> Self {
        Self {
            folder: find.folder.as_ref().map(|folder| (folder.clone(), folder_key(folder))),
            project: find.project.clone(),
            words: find.words.iter().flat_map(|words| words.split_whitespace()).map(str::to_lowercase).collect(),
        }
    }

    /// Whether it leaves out sessions that only their start can tell.
    fn narrow(&self) -> bool {
        self.folder.is_some() || self.project.is_some() || !self.words.is_empty()
    }

    fn fits(&self, start: &Start, title: &str) -> bool {
        let same = |(folder, key): &(String, Option<String>)| {
            *folder == start.folder || key.is_some() && folder_key(&start.folder) == *key
        };
        if self.project.as_deref().is_some_and(|name| last_part(&start.folder) != name)
            || self.folder.as_ref().is_some_and(|wanted| !same(wanted))
        {
            return false;
        }
        let text = [title, &start.title, &start.folder, &start.first].join("\n").to_lowercase();
        self.words.iter().all(|word| text.contains(word))
    }
}

/// One page of sessions. What does not fit is left out before the page is made, so each is full.
pub fn list(env: &dyn Env, find: &Find) -> Page {
    let wanted = Wanted::new(find);
    let mut all = saved(env, find.harness.as_deref(), find.folder.as_deref());
    if wanted.narrow() {
        all = newest_of_each(all);
    }
    if let Some(before) = &find.before {
        let Some((at, id)) = place(before) else { return Page::default() };
        all.retain(|one| one.updated < at || one.updated == at && one.id.as_str() > id);
    }
    let mut rows = first_that_fit(&all, &wanted, find.limit.saturating_add(1), env.is_windows());
    let more = rows.len() > find.limit;
    rows.truncate(find.limit);
    let next = rows.last().filter(|_| more).map(|(at, row)| format!("{at}-{}", row.session.id));
    let mut sessions: Vec<Found> = rows.into_iter().map(|(_, row)| row).collect();
    mark(env, &mut sessions);
    Page { sessions, next }
}

/// The newest sessions of one folder or of all, without asking which are still open.
pub(crate) fn recent(env: &dyn Env, folder: Option<&str>, harness: Option<&str>, limit: usize) -> Vec<SessionSummary> {
    let wanted = Wanted::new(&Find { folder: folder.map(Into::into), ..Find::default() });
    let all = newest_of_each(saved(env, harness, folder));
    let rows = first_that_fit(&all, &wanted, limit, env.is_windows());
    rows.into_iter().map(|(_, found)| found.session).collect()
}

/// Where a page ended: the second and the id of its last session. Both together find the place
/// again when that session was written to in the meantime.
fn place(before: &str) -> Option<(i64, &str)> {
    let (at, id) = before.rsplit_once('-')?;
    Some((at.parse().ok()?, id))
}

/// Says which ones are still open, and takes the command away that would open them again.
fn mark(env: &dyn Env, sessions: &mut [Found]) {
    if sessions.is_empty() {
        return;
    }
    let open = running(env);
    for found in sessions.iter_mut().filter(|found| open.contains(&found.session.id)) {
        found.running = true;
        found.session.command.clear();
    }
}

/// Opens the sessions in their order, some side by side, until there are enough that fit.
fn first_that_fit(all: &[Saved], wanted: &Wanted, most: usize, windows: bool) -> Vec<(i64, Found)> {
    let look = |one: &Saved| {
        let start = one.start(!wanted.words.is_empty())?;
        let session = one.summary(&start, windows)?;
        let fits = wanted.fits(&start, &session.title);
        fits.then_some((one.updated, Found { session, folder: start.folder, running: false }))
    };
    let mut rows = Vec::new();
    for some in all.chunks(most.clamp(16, 128)) {
        let found = thread::scope(|scope| {
            let parts: Vec<_> = some.chunks(16).map(|part| scope.spawn(|| part.iter().filter_map(look).collect())).collect();
            parts.into_iter().map(|part| part.join().unwrap_or_default()).collect::<Vec<Vec<_>>>()
        });
        rows.extend(found.into_iter().flatten());
        if rows.len() >= most {
            break;
        }
    }
    rows.truncate(most);
    rows
}

/// One session by the id of its row, with where it is kept.
fn locate(env: &dyn Env, id: &str) -> Option<(StoreLocation, Found)> {
    if !is_row_id(id) {
        return None;
    }
    let one = saved(env, None, None).into_iter().find(|one| one.id == id)?;
    let start = one.start(false)?;
    let session = one.summary(&start, env.is_windows())?;
    Some(((*one.store).clone(), Found { session, folder: start.folder, running: false }))
}

/// The session with this id, in whatever folder it ran.
pub fn one(env: &dyn Env, id: &str) -> Option<Found> {
    let mut found = [locate(env, id)?.1];
    mark(env, &mut found);
    let [found] = found;
    Some(found)
}

/// The same for one folder only, without asking whether it is still open.
pub(crate) fn one_in(env: &dyn Env, folder: &str, id: &str) -> Option<SessionSummary> {
    let found = locate(env, id)?.1;
    crate::same_folder(&found.folder, folder).then_some(found.session)
}

/// The sessions whose id starts like this, or whose own program calls them so.
pub fn named(env: &dyn Env, name: &str) -> Vec<Found> {
    let start_of_id = name.len() >= 4 && name.bytes().all(|b| b.is_ascii_hexdigit());
    let maybe = |one: &Saved| start_of_id && one.id.starts_with(name) || one.may_be(name);
    let look = |one: Saved| {
        let start = one.start(false)?;
        let session = one.summary(&start, env.is_windows())?;
        let fits = start_of_id && one.id.starts_with(name) || session.session == name;
        fits.then_some(Found { session, folder: start.folder, running: false })
    };
    let mut found: Vec<Found> = saved(env, None, None).into_iter().filter(maybe).filter_map(look).collect();
    mark(env, &mut found);
    found
}

/// The newest turns of one session, or those before the turn at `before`.
pub fn read(env: &dyn Env, id: &str, before: Option<usize>, limit: usize) -> Result<Part, SessionError> {
    let (store, found) = locate(env, id).ok_or_else(|| SessionError::Unavailable("Eva does not find this session.".into()))?;
    let (end, mut seen) = (before.unwrap_or(usize::MAX), 0);
    let mut turns = VecDeque::new();
    walk(&found.session, &store.root, u64::MAX, &mut |turn| {
        if seen < end {
            seen += 1;
            turns.push_back(turn);
            if turns.len() > limit {
                turns.pop_front();
            }
        }
        seen < end
    })?;
    Ok(Part { first: seen - turns.len(), turns: turns.into() })
}
