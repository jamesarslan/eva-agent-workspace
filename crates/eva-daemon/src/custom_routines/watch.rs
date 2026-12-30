//! Routines that start when a web page or a project folder changes. Eva looks by itself, without a
//! model. The first look only remembers what is there.
//!
//! What was seen is remembered as soon as a run has started with it, and not before: a change that
//! is found while the routine is busy, waits for a sign-in or has started too often stays for later.

use std::collections::BTreeMap;
use std::path::{Path as FilePath, PathBuf};

use super::*;
use super::given::{self, Given, Start};
use crate::projects;

/// How often Eva looks at a page when nothing else was said.
pub(crate) const PAGE_HOURS: u32 = 3;
const FOLDER_SECS: i64 = 20;
const MAX_LINES: usize = 4_000;
const MAX_FILES: usize = 5_000;
const MAX_DEPTH: usize = 4;
/// Longest new text of a page, or of all new files together.
const MAX_TEXT: usize = 12_000;
const MAX_FILE_TEXT: usize = 4_000;
/// Largest file in which Eva looks for new lines, and the most lines it marks in a folder.
const MAX_COMPARED: u64 = 100_000;
const MAX_MARKS: usize = 20_000;
const MAX_NAMED: usize = 30;

pub(super) fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS routine_watches (
            routine TEXT PRIMARY KEY,
            target TEXT NOT NULL,
            known TEXT NOT NULL,
            next TEXT,
            found TEXT NOT NULL DEFAULT '',
            private INTEGER NOT NULL DEFAULT 0,
            seen TEXT NOT NULL DEFAULT '',
            problem TEXT NOT NULL DEFAULT '',
            checked TEXT NOT NULL,
            changed TEXT
        );",
    )
    .map_err(|e| format!("routine_watches schema init failed: {e}"))
}

/// What Eva saw last, for the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub checked_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<String>,
    /// The last change in a few words, such as `invoice-12.pdf`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Why the last look gave nothing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub problem: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct File {
    pub size: u64,
    pub changed: i64,
    /// A short mark for each line of a text file, to tell later which lines are new.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<u32>,
}

impl File {
    fn same(&self, other: Option<&File>) -> bool {
        other.is_some_and(|o| (self.size, self.changed) == (o.size, o.changed))
    }
}

fn mark(line: &str) -> u32 {
    use sha2::Digest;
    let sum = sha2::Sha256::digest(line.trim().as_bytes());
    u32::from_be_bytes([sum[0], sum[1], sum[2], sum[3]])
}

fn marks(text: &str) -> Vec<u32> {
    text.lines().filter(|l| !l.trim().is_empty()).map(mark).collect()
}
pub(crate) type Files = BTreeMap<String, File>;

/// Looking at pages and folders, so that tests need neither.
pub(crate) trait Eyes: Send + Sync {
    /// The readable text of a public page.
    fn page(&self, address: &str) -> Result<String, String>;
    fn folder(&self, folder: &FilePath) -> Result<Files, String>;
    fn text(&self, file: &FilePath, most: usize) -> Option<String>;
}

/// The same reader and the same checks as `read_page`, and the disk of this computer.
pub(crate) struct OwnEyes {
    pub cfg: Arc<EvaConfig>,
    pub data: PathBuf,
}

impl Eyes for OwnEyes {
    fn page(&self, address: &str) -> Result<String, String> {
        let reader = crate::web_search::reader(&self.cfg, &self.data)
            .ok_or("Reading web pages is switched off on this computer.")?;
        reader.read_page(address).map(|page| page.markdown).map_err(|e| e.to_string())
    }

    fn folder(&self, folder: &FilePath) -> Result<Files, String> {
        let mut files = Files::new();
        let mut open = vec![(folder.to_path_buf(), String::new(), 0)];
        while let Some((dir, under, depth)) = open.pop() {
            let entries = match std::fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(_) if depth > 0 => continue,
                Err(_) => return Err("The folder cannot be read now.".into()),
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                // Links are not followed, so a look stays inside the folder.
                let Ok(kind) = entry.file_type() else { continue };
                if kind.is_symlink() || passing(&name) {
                    continue;
                }
                let path = format!("{under}{name}");
                if kind.is_dir() {
                    if depth < MAX_DEPTH && !matches!(name.as_str(), "node_modules" | "target" | "venv" | "__pycache__") {
                        open.push((entry.path(), format!("{path}/"), depth + 1));
                    }
                } else if let Ok(meta) = entry.metadata() {
                    let changed = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
                    files.insert(path, File { size: meta.len(), changed: changed.map_or(0, |d| d.as_millis() as i64), lines: Vec::new() });
                    if files.len() > MAX_FILES {
                        return Err(format!("This folder holds more than {MAX_FILES} files. Choose a smaller one."));
                    }
                }
            }
        }
        Ok(files)
    }

    fn text(&self, file: &FilePath, most: usize) -> Option<String> {
        use std::io::Read;
        const PLAIN: [&str; 14] =
            ["txt", "md", "csv", "tsv", "json", "xml", "html", "htm", "yaml", "yml", "log", "srt", "vtt", "eml"];
        let kind = file.extension()?.to_str()?.to_ascii_lowercase();
        if !PLAIN.contains(&kind.as_str()) {
            return None;
        }
        let mut bytes = Vec::new();
        std::fs::File::open(file).ok()?.take(most as u64 * 4).read_to_end(&mut bytes).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        (!text.contains('\0') && !text.trim().is_empty()).then(|| given::cut(text.trim(), most))
    }
}

/// Hidden files and files that another program is still writing.
fn passing(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    name.starts_with('.')
        || name.starts_with("~$")
        || [".crdownload", ".download", ".part", ".partial", ".tmp"].iter().any(|end| low.ends_with(end))
}

// What a schedule may watch ----------------------------------------------------------------------

/// The public https address that a routine may watch, without its fragment.
pub(crate) fn address(db: &EvaDb, raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    let text = if raw.contains("://") { raw.to_owned() } else { format!("https://{raw}") };
    let mut url = url::Url::parse(&text).map_err(|_| WHICH_PAGE.to_string())?;
    if site_host(&text).is_none() || text.len() > 500 {
        return Err(WHICH_PAGE.into());
    }
    url.set_fragment(None);
    if db.secrets_vault.unsafe_for_memory(url.as_str()) {
        return Err("This address holds a password or key. Use one without it.".into());
    }
    Ok(url.into())
}
const WHICH_PAGE: &str = "Give the address of a public page, such as https://example.com/tenders.";

/// The real path of a folder that this routine may watch: a project folder or one inside it.
pub(crate) fn folder(db: &EvaDb, raw: &str) -> Result<PathBuf, String> {
    let folder = projects::resolve_anywhere(raw, &projects::Home::current()).map_err(|e| e.message())?;
    match projects::switched_on_folders(db).iter().any(|project| folder.starts_with(project)) {
        true => Ok(folder),
        false => Err(NOT_A_PROJECT.into()),
    }
}
/// A folder of the person that can become a project with their click: inside their home folder and
/// not hidden.
pub(crate) fn can_be_project(db: &EvaDb, raw: &str) -> Result<PathBuf, String> {
    let home = projects::Home::current();
    let folder = projects::resolve_in_home(raw, &home).map_err(|e| e.message())?;
    projects::check_project_folder(&folder, &home, &db.data_dir()).map_err(|e| e.message())?;
    Ok(folder)
}
pub(crate) const NOT_A_PROJECT: &str =
    "Eva may only look into your project folders. Add this folder in Work first, then choose it here.";

// Pages ------------------------------------------------------------------------------------------

/// The lines of a page that say something: without addresses, and without lines that only count or
/// tell the time.
fn lines(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut have = HashSet::new();
    for line in text.lines() {
        let line = without_links(line);
        let line = line.trim_matches(|c: char| c.is_whitespace() || "#*->|_".contains(c));
        if matters(line) && have.insert(line.to_owned()) {
            out.push(line.to_owned());
            if out.len() == MAX_LINES {
                break;
            }
        }
    }
    out
}

/// `[Offer](https://example.com/?visit=81)` counts as `Offer`, since such addresses change by themselves.
fn without_links(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find("](") {
        out.push_str(&rest[..at]);
        rest = rest[at + 2..].split_once(')').map_or("", |(_, after)| after);
    }
    (out + rest).replace(['[', ']'], "").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn matters(line: &str) -> bool {
    const PASSING: [&str; 44] = [
        "ago", "just", "now", "today", "yesterday", "last", "updated", "update", "the", "and", "min", "mins", "minute",
        "minutes", "hour", "hours", "day", "days", "second", "seconds", "sec", "week", "weeks", "month", "months",
        "views", "view", "visitors", "visits", "online", "people", "users", "likes", "comments", "shares", "followers",
        "readers", "utc", "gmt", "cet", "cest", "est", "pst", "copyright",
    ];
    line.split(|c: char| !c.is_alphabetic())
        .map(str::to_lowercase)
        .any(|word| word.chars().count() >= 3 && !PASSING.contains(&word.as_str()) && !a_date(&word))
}

fn a_date(word: &str) -> bool {
    const PARTS: [&str; 19] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec", "mon", "tue", "wed", "thu",
        "fri", "sat", "sun",
    ];
    const LONG: [&str; 19] = [
        "january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november",
        "december", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday",
    ];
    PARTS.contains(&word) || LONG.contains(&word)
}

/// A page that asks whether a person is there says nothing about the real one.
fn asks_for_a_person(lines: &[String]) -> bool {
    const ASKS: [&str; 7] = [
        "just a moment", "checking your browser", "checking if the site connection is secure", "are you a robot",
        "are you human", "not a robot", "unusual traffic",
    ];
    lines.len() < 25 && lines.iter().any(|l| { let l = l.to_lowercase(); ASKS.iter().any(|a| l.contains(a)) })
}

// State ------------------------------------------------------------------------------------------

struct State {
    known: String,
    next: Option<String>,
    found: String,
    private: bool,
    seen: String,
    problem: String,
    checked: DateTime<Utc>,
}

/// What a look found.
struct Look {
    known: String,
    next: Option<String>,
    found: String,
    private: bool,
    seen: String,
}

fn target(rec: &CustomRoutineRecord) -> String {
    format!("{} {}", rec.schedule.kind.as_str(), rec.schedule.on.as_deref().unwrap_or(""))
}

fn state(db: &EvaDb, rec: &CustomRoutineRecord) -> Option<State> {
    db.open_conn()
        .ok()?
        .query_row(
            "SELECT known,next,found,private,seen,checked,problem FROM routine_watches WHERE routine=?1 AND target=?2",
            params![rec.id, target(rec)],
            |r| {
                let checked: String = r.get(5)?;
                Ok(State {
                    known: r.get(0)?,
                    next: r.get(1)?,
                    found: r.get(2)?,
                    private: r.get(3)?,
                    seen: r.get(4)?,
                    problem: r.get(6)?,
                    checked: DateTime::parse_from_rfc3339(&checked).map_or(DateTime::<Utc>::MIN_UTC, |d| d.with_timezone(&Utc)),
                })
            },
        )
        .optional()
        .ok()
        .flatten()
}

pub(super) fn seen(db: &EvaDb, rec: &CustomRoutineRecord) -> Option<Seen> {
    if !watches(rec) {
        return None;
    }
    db.open_conn()
        .ok()?
        .query_row(
            "SELECT checked,changed,seen,problem FROM routine_watches WHERE routine=?1 AND target=?2",
            params![rec.id, target(rec)],
            |r| Ok(Seen { checked_at: r.get(0)?, changed_at: r.get(1)?, text: r.get(2)?, problem: r.get(3)? }),
        )
        .optional()
        .ok()
        .flatten()
}

/// Forget what was seen, so that the next look only remembers.
pub(super) fn forget(conn: &Connection, id: &str) {
    let _ = conn.execute("DELETE FROM routine_watches WHERE routine=?1", [id]);
    if let Ok(mut glances) = glances().lock() {
        glances.remove(id);
    }
}

/// What a routine watches, in words.
pub(crate) fn place_of(rec: &CustomRoutineRecord) -> Option<String> {
    let on = rec.schedule.on.as_deref().filter(|_| watches(rec))?;
    Some(if rec.schedule.kind == ScheduleKind::NewFiles { place(on) } else { on.trim_start_matches("https://").trim_end_matches('/').to_owned() })
}

pub(super) fn watches(rec: &CustomRoutineRecord) -> bool {
    matches!(rec.schedule.kind, ScheduleKind::PageChanges | ScheduleKind::NewFiles)
}

fn iso(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn save(db: &EvaDb, rec: &CustomRoutineRecord, look: Result<Look, String>, now: DateTime<Utc>) -> Result<(), String> {
    let conn = db.open_conn()?;
    let done = match look {
        Ok(look) => conn.execute(
            "INSERT INTO routine_watches(routine,target,known,next,found,private,seen,problem,checked,changed)
             VALUES(?1,?2,?3,?4,?5,?6,?7,'',?8,CASE WHEN ?4 IS NULL THEN NULL ELSE ?8 END)
             ON CONFLICT(routine) DO UPDATE SET known=excluded.known,next=excluded.next,found=excluded.found,
             private=excluded.private,problem='',checked=excluded.checked,
             seen=CASE WHEN target!=excluded.target OR excluded.next IS NOT NULL THEN excluded.seen ELSE seen END,
             changed=CASE WHEN target!=excluded.target THEN excluded.changed ELSE COALESCE(excluded.changed,changed) END,
             target=excluded.target",
            params![rec.id, target(rec), look.known, look.next, look.found, look.private, look.seen, iso(now)],
        ),
        // A look that gave nothing is no change, and what was known stays.
        Err(problem) => conn.execute(
            "INSERT INTO routine_watches(routine,target,known,problem,checked) VALUES(?1,?2,'',?3,?4)
             ON CONFLICT(routine) DO UPDATE SET problem=excluded.problem,checked=excluded.checked,
             known=CASE WHEN target!=excluded.target THEN '' ELSE known END,
             next=CASE WHEN target!=excluded.target THEN NULL ELSE next END,target=excluded.target",
            params![rec.id, target(rec), problem, iso(now)],
        ),
    };
    done.map(|_| ()).map_err(|e| e.to_string())
}

// Looking ----------------------------------------------------------------------------------------

/// The look before at a folder, to tell a finished file from one that still grows, and a deleted one
/// from one that is only being replaced.
struct Glance {
    place: String,
    at: DateTime<Utc>,
    /// Nothing when the folder could not be read.
    files: Option<Files>,
}

fn glances() -> &'static Mutex<HashMap<String, Glance>> {
    static GLANCES: OnceLock<Mutex<HashMap<String, Glance>>> = OnceLock::new();
    GLANCES.get_or_init(Mutex::default)
}

fn look_at_page(eyes: &dyn Eyes, on: &str, known: Option<&str>) -> Result<Look, String> {
    let now = lines(&eyes.page(on)?);
    if now.is_empty() {
        return Err("The page gave no text to read.".into());
    }
    if asks_for_a_person(&now) {
        return Err("The page asks whether a person is there, so Eva cannot watch it.".into());
    }
    let next = json!(now).to_string();
    let known: Option<HashSet<String>> = known.and_then(|k| serde_json::from_str(k).ok());
    let fresh: Vec<&String> = known.iter().flat_map(|k| now.iter().filter(|l| !k.contains(*l))).collect();
    if fresh.is_empty() {
        return Ok(Look { known: next, next: None, found: String::new(), private: false, seen: String::new() });
    }
    let text = fresh.iter().map(|l| l.as_str()).collect::<Vec<_>>().join("\n");
    Ok(Look {
        known: json!(known).to_string(),
        next: Some(next),
        found: given::cut(&text, MAX_TEXT),
        private: false,
        seen: summarize_line(fresh[0]),
    })
}

fn summarize_line(line: &str) -> String {
    match line.char_indices().nth(120) {
        Some((at, _)) => format!("{}…", line[..at].trim_end()),
        None => line.to_owned(),
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} bytes"),
        1024..=1_048_575 => format!("{} KB", bytes / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

fn look_at_folder(
    db: &EvaDb,
    eyes: &dyn Eyes,
    rec: &CustomRoutineRecord,
    on: &str,
    known: Option<&str>,
    at: DateTime<Utc>,
) -> Result<Look, String> {
    let glance = |files: Option<Files>| {
        let glance = Glance { place: on.to_owned(), at, files };
        glances().lock().ok().and_then(|mut g| g.insert(rec.id.clone(), glance))
    };
    // Asked again each time: the project may be off or gone by now.
    let found = folder(db, on).and_then(|folder| eyes.folder(&folder).map(|files| (folder, files)));
    let (folder, mut now) = match found {
        Ok(found) => found,
        Err(problem) => {
            glance(None);
            return Err(problem);
        }
    };
    let last = glance(Some(now.clone())).filter(|g| g.place == on);
    let last_at = last.as_ref().map(|g| g.at);
    let before = last.and_then(|g| g.files);
    let Some(known) = known.and_then(|k| serde_json::from_str::<Files>(k).ok()) else {
        let mut left = MAX_MARKS;
        for (name, file) in now.iter_mut().filter(|(_, file)| file.size <= MAX_COMPARED) {
            let lines = eyes.text(&folder.join(name), MAX_COMPARED as usize).map(|text| marks(&text)).unwrap_or_default();
            if lines.len() > left {
                break;
            }
            left -= lines.len();
            file.lines = lines;
        }
        return Ok(Look { known: json!(now).to_string(), next: None, found: String::new(), private: false, seen: String::new() });
    };
    let mut next = Files::new();
    let mut fresh = Vec::new();
    for (name, file) in &now {
        let old = known.get(name);
        if let Some(old) = old.filter(|_| file.same(old)) {
            next.insert(name.clone(), old.clone());
        } else if file.same(before.as_ref().and_then(|b| b.get(name))) {
            next.insert(name.clone(), file.clone());
            fresh.push((name, file, old));
        } else if let Some(old) = old {
            // Still being written. The next look decides.
            next.insert(name.clone(), old.clone());
        }
    }
    // Deleted since the look before last. What the routine's own run cleared away starts no other run.
    let mut gone = Vec::new();
    for (name, old) in known.iter().filter(|(name, _)| !now.contains_key(*name)) {
        match &before {
            Some(before) if !before.contains_key(name) => gone.push(name),
            _ if ran_since(db, rec, last_at) => {}
            _ => drop(next.insert(name.clone(), old.clone())),
        }
    }
    if fresh.is_empty() && gone.is_empty() {
        let next = json!(next).to_string();
        return Ok(Look { known: next, next: None, found: String::new(), private: false, seen: String::new() });
    }
    let mut found = String::new();
    let mut texts = String::new();
    let mut marked: usize = next.values().map(|f| f.lines.len()).sum();
    for (name, file, old) in fresh.iter().take(MAX_NAMED) {
        found += &format!("- {name} ({}, {})\n", if old.is_none() { "new" } else { "changed" }, size(file.size));
        let Some(mut text) = eyes.text(&folder.join(name), MAX_COMPARED as usize) else { continue };
        // Of the whole file: what gives a key away may stand on a line that did not change.
        let secret = db.secrets_vault.unsafe_for_memory(&text);
        let mut what = "Text";
        if file.size <= MAX_COMPARED {
            let lines = marks(&text);
            if let Some(old) = old.filter(|old| !old.lines.is_empty()) {
                let had: HashSet<u32> = old.lines.iter().copied().collect();
                what = "New and changed lines";
                text = text.lines().filter(|l| !l.trim().is_empty() && !had.contains(&mark(l))).collect::<Vec<_>>().join("\n");
            }
            if let Some(file) = next.get_mut(*name).filter(|_| marked + lines.len() <= MAX_MARKS) {
                marked += lines.len();
                file.lines = lines;
            }
        }
        let room = MAX_TEXT.saturating_sub(texts.chars().count()).min(MAX_FILE_TEXT);
        if room > 200 {
            texts += &match secret {
                true => format!("\n{what} of {name}: left out, because it may hold a password or key.\n"),
                false if text.is_empty() => format!("\n{what} of {name}: none. Lines were only removed or moved.\n"),
                false => format!("\n{what} of {name}:\n{}\n", given::cut(&text, room)),
            };
        }
    }
    let next = json!(next).to_string();
    for name in gone.iter().take(MAX_NAMED.saturating_sub(fresh.len())) {
        found += &format!("- {name} (deleted)\n");
    }
    let all = fresh.len() + gone.len();
    if all > MAX_NAMED {
        found += &format!("- and {} more\n", all - MAX_NAMED);
    }
    if texts.is_empty() {
        found += "\nOnly the names and sizes are given. The files themselves are not read here.\n";
    }
    let first = fresh.first().map_or_else(|| format!("{} (deleted)", gone[0]), |file| file.0.clone());
    let seen = if all == 1 { first } else { format!("{first} and {} more", all - 1) };
    Ok(Look { known: json!(known).to_string(), next: Some(next), found: found + &texts, private: true, seen: summarize_line(&seen) })
}

/// Whether the routine ran at some time after `at`.
fn ran_since(db: &EvaDb, rec: &CustomRoutineRecord, at: Option<DateTime<Utc>>) -> bool {
    let after = |time: &String| DateTime::parse_from_rfc3339(time).is_ok_and(|time| at.is_some_and(|at| time >= at));
    last_run(db, &rec.id, true).is_some_and(|run| after(&run.started_at) || run.finished_at.as_ref().is_none_or(after))
}

fn look(db: &EvaDb, eyes: &dyn Eyes, rec: &CustomRoutineRecord, now: DateTime<Utc>) {
    let have = state(db, rec);
    let known = have.as_ref().map(|s| s.known.as_str()).filter(|k| !k.is_empty());
    let on = rec.schedule.on.as_deref().unwrap_or("");
    let found = match rec.schedule.kind {
        ScheduleKind::PageChanges if rec.free_search => Err(FREE_SEARCH_ONLY.into()),
        ScheduleKind::PageChanges => look_at_page(eyes, on, known),
        _ => look_at_folder(db, eyes, rec, on, known, now),
    };
    // A folder is looked at often. Nothing is written while it stays as it was.
    let same = have.as_ref().zip(found.as_ref().ok()).is_some_and(|(have, look)| {
        have.known == look.known && have.next == look.next && have.problem.is_empty()
    });
    if same && have.is_some_and(|s| now - s.checked < ChronoDuration::minutes(5)) {
        return;
    }
    if let Err(e) = save(db, rec, found, now) {
        eprintln!("routines: could not remember what a watched place shows: {e}");
    }
}

fn due(rec: &CustomRoutineRecord, have: Option<&State>, now: DateTime<Utc>) -> bool {
    if rec.schedule.kind == ScheduleKind::PageChanges {
        let every = ChronoDuration::hours(i64::from(rec.schedule.hours.unwrap_or(PAGE_HOURS).max(1)));
        return have.is_none_or(|s| now - s.checked >= every || s.checked > now);
    }
    let every = ChronoDuration::seconds(FOLDER_SECS);
    let last = glances().lock().ok().and_then(|g| g.get(&rec.id).map(|g| g.at));
    have.is_none() || last.is_none_or(|at| now - at >= every || at > now)
}

fn looking() -> &'static Mutex<HashSet<String>> {
    static LOOKING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    LOOKING.get_or_init(Mutex::default)
}

/// The looks that began and the runs that started in one pass.
#[derive(Default)]
pub(super) struct Pass {
    #[cfg_attr(not(test), allow(dead_code))]
    pub looks: Vec<std::thread::JoinHandle<()>>,
    pub runs: Vec<mpsc::Receiver<CustomRoutineRun>>,
}

/// Start the routines whose page or folder has changed, and look again where it is time.
pub(super) fn tick(
    cfg: &Arc<EvaConfig>,
    db: &EvaDb,
    clock: &dyn RoutineClock,
    loader: Option<Arc<dyn PluginLoader>>,
    eyes: &Arc<dyn Eyes>,
) -> Pass {
    let mut pass = Pass::default();
    for rec in list_records(db).unwrap_or_default().into_iter().filter(|r| r.enabled && watches(r)) {
        if looking().lock().is_ok_and(|l| l.contains(&rec.id)) {
            continue;
        }
        let have = state(db, &rec);
        let now = clock.now_utc();
        if let Some(have) = have.as_ref().filter(|s| s.next.is_some()) {
            if let Some(done) = start(cfg, db, &rec, have, clock, loader.clone()) {
                pass.runs.push(done);
                continue;
            }
        }
        if !due(&rec, have.as_ref(), now) {
            continue;
        }
        if let Ok(mut looking) = looking().lock() {
            looking.insert(rec.id.clone());
        }
        let (db, eyes) = (db.clone(), Arc::clone(eyes));
        // A slow site or disk must not hold up the other routines.
        pass.looks.push(std::thread::spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| look(&db, eyes.as_ref(), &rec, now)));
            if let Ok(mut looking) = looking().lock() {
                looking.remove(&rec.id);
            }
        }));
    }
    pass
}

fn start(
    cfg: &Arc<EvaConfig>,
    db: &EvaDb,
    rec: &CustomRoutineRecord,
    have: &State,
    clock: &dyn RoutineClock,
    loader: Option<Arc<dyn PluginLoader>>,
) -> Option<mpsc::Receiver<CustomRoutineRun>> {
    if is_running(&rec.id) || signing_in(db, rec) || !waits_for(db, rec).is_empty() || often(db, rec, clock.now_utc()) {
        return None;
    }
    let on = rec.schedule.on.as_deref().unwrap_or("");
    let page = rec.schedule.kind == ScheduleKind::PageChanges;
    let about = match page {
        true => format!("The page {on} has changed. This is the text that is new there."),
        false => format!("Files arrived, changed or were deleted in the folder {}.", place(on)),
    };
    let trigger = RoutineRunTrigger {
        kind: if page { "page" } else { "files" }.into(),
        run_id: String::new(),
        outcome: "done".into(),
        name: Some(have.seen.clone()),
    };
    let start = Start {
        text: given::with(&chain::request(db, rec, &rec.prompt), &about, &have.found),
        given: if have.private { Given::Private } else { Given::Outside },
    };
    match start_custom_inner(cfg, db, rec, None, None, Some(trigger), Some(start), clock, loader) {
        Ok(StartCustomResult::Started { done, .. }) => {
            let _ = db.open_conn().and_then(|c| {
                c.execute("UPDATE routine_watches SET known=next,next=NULL,found='' WHERE routine=?1 AND next IS NOT NULL", [&rec.id])
                    .map_err(|e| e.to_string())
            });
            Some(done)
        }
        _ => None,
    }
}

/// A folder as people write it, such as `~/inbox`.
pub(crate) fn place(folder: &str) -> String {
    let home = projects::Home::current();
    let inside = FilePath::new(folder).strip_prefix(home.canonical()).ok().filter(|rest| !rest.as_os_str().is_empty());
    inside.map_or_else(|| folder.to_owned(), |rest| format!("~/{}", rest.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lines_that_say_something_count() {
        let page = "# Tenders\n\n[Road works, closes 12 May](https://example.com/t/1?visit=99)\nLast updated 3 minutes ago\n1,204 views\n12.05.2026 10:31\n* Road works, closes 12 May\n© 2026";
        assert_eq!(lines(page), ["Tenders", "Road works, closes 12 May"]);
        assert!(asks_for_a_person(&lines("Just a moment...\nChecking your browser before you go on")));
        assert!(!asks_for_a_person(&lines("Tender for a robot\nSupply of two robots")));
    }

    #[test]
    fn files_that_are_hidden_or_half_written_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["invoice.pdf", ".secret", "film.mp4.part", "~$plan.docx", "deep/note.md"] {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "Pay 20").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", dir.path().join("elsewhere")).unwrap();
        let eyes = OwnEyes { cfg: Arc::new(EvaConfig::default()), data: dir.path().into() };
        let files = eyes.folder(dir.path()).unwrap();
        assert_eq!(files.keys().collect::<Vec<_>>(), ["deep/note.md", "invoice.pdf"]);
        assert_eq!(eyes.text(&dir.path().join("deep/note.md"), 100).as_deref(), Some("Pay 20"));
        assert_eq!(eyes.text(&dir.path().join("invoice.pdf"), 100), None);
    }
}
