//! Measures note recall on made-up notes and questions, before and after ranking.
//! "Before" repeats the search Eva used until 0.24.1. "After" is the real prompt.
use super::*;
use serde_json::Value;

struct Score {
    name: &'static str,
    /// Questions whose wanted notes all reached the prompt.
    found: usize,
    /// Questions whose first note was a wanted one.
    first: usize,
    /// Notes in the prompt that the question did not need, over all questions.
    extra: usize,
    /// Prompts that held a note the owner had replaced.
    outdated: usize,
}

struct Set {
    db: EvaDb,
    folder: std::path::PathBuf,
    scope: String,
    notes: Vec<(String, String)>,
    questions: Vec<Value>,
    _dir: tempfile::TempDir,
}

impl Set {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("demo-repo");
        fs::create_dir(&folder).unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        db.set_memory_plugin_config(&MemoryPluginConfig { global_memory_enabled: true, ..Default::default() }).unwrap();
        let scope = db.bind_memory_scope(folder.to_str(), None, true, true).unwrap().id;
        let set: Value = serde_json::from_str(include_str!("recall_set.json")).unwrap();
        let conn = db.open_conn().unwrap();
        let mut notes = Vec::new();
        for note in set["notes"].as_array().unwrap() {
            let text = |key: &str| note[key].as_str().unwrap().to_owned();
            let date = (Utc::now() - chrono::Duration::days(note["age_days"].as_i64().unwrap()))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            let tags: Vec<_> = note["tags"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            let place = if text("place") == "global" { "global" } else { scope.as_str() };
            let source = if text("title") == "From a message" { "marked" } else { "user" };
            conn.execute(
                "INSERT INTO scoped_memories(id,scope_id,kind,title,body,tags,source,helpful_count,unhelpful_count,updated_at,created_at,replaced_by)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10,?11)",
                params![text("id"), place, text("kind"), text("title"), text("body"), tags.join(", "), source,
                    note["helpful"].as_i64(), note["unhelpful"].as_i64(), date, note["replaced_by"].as_str()],
            ).unwrap();
            notes.push((text("id"), text("body")));
        }
        let questions = set["questions"].as_array().unwrap().clone();
        assert!(notes.len() >= 40 && questions.len() >= 25);
        Self { db, folder, scope, notes, questions, _dir: dir }
    }

    /// The IDs in a prompt, in order. Every note body in the set is unique.
    fn ids(&self, block: Option<String>) -> Vec<String> {
        block.unwrap_or_default().lines().filter_map(|line| {
            self.notes.iter().find(|(_, body)| line.contains(body)).map(|(id, _)| id.clone())
        }).collect()
    }

    fn before(&self, question: &str) -> Vec<String> {
        let conn = self.db.open_conn().unwrap();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE temp.old_fts USING fts5(title, body, tags);
             INSERT INTO temp.old_fts(rowid,title,body,tags) SELECT seq,title,body,tags FROM scoped_memories;",
        ).unwrap();
        let mut seen = std::collections::HashSet::new();
        let terms: Vec<_> = question.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
            .filter(|w| w.len() >= 2 && seen.insert(w.to_lowercase())).map(|w| format!("\"{w}\"")).collect();
        let mut lines = Vec::new();
        for scope in [self.scope.as_str(), "global"] {
            let read = |sql: &str, with: &[&dyn rusqlite::ToSql]| -> Vec<(String, String)> {
                conn.prepare(sql).unwrap().query_map(with, |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect()
            };
            let mut notes = read(
                "SELECT m.id, '- [' || m.kind || '] ' || m.title || ': ' || m.body FROM scoped_memories m
                 JOIN temp.old_fts f ON f.rowid=m.seq WHERE m.scope_id=?1 AND old_fts MATCH ?2
                 ORDER BY rank, m.helpful_count-m.unhelpful_count DESC, m.updated_at DESC, m.seq DESC LIMIT 2",
                &[&scope, &terms.join(" OR ")]);
            for note in read(
                "SELECT m.id, '- [' || m.kind || '] ' || m.title || ': ' || m.body FROM scoped_memories m WHERE m.scope_id=?1
                 ORDER BY m.helpful_count-m.unhelpful_count DESC, m.updated_at DESC, m.seq DESC LIMIT 8", &[&scope]) {
                if !notes.contains(&note) { notes.push(note); }
            }
            lines.extend(notes.into_iter().take(8).enumerate());
        }
        lines.sort_by_key(|(position, _)| *position);
        // The same room as the real prompt: 1,200 characters with its frame.
        let mut left = MAX_SCOPED_CONTEXT_CHARS - 110;
        let mut ids = Vec::new();
        for (_, (id, line)) in lines {
            let size = line.chars().count() + "[All projects] ".len();
            if left < 32 { break; }
            left = left.saturating_sub(size);
            ids.push(id);
        }
        ids
    }

    fn after(&self, question: &str) -> Vec<String> {
        self.ids(self.db.render_scoped_for_request(Some(&self.folder), question))
    }

    fn measure(&self, name: &'static str, recall: impl Fn(&str) -> Vec<String>) -> Score {
        let mut score = Score { name, found: 0, first: 0, extra: 0, outdated: 0 };
        for question in &self.questions {
            let list = |key: &str| -> Vec<String> {
                question[key].as_array().unwrap().iter().map(|id| id.as_str().unwrap().to_owned()).collect()
            };
            let (want, avoid) = (list("want"), list("avoid"));
            let got = recall(question["ask"].as_str().unwrap());
            score.extra += got.iter().filter(|id| !want.contains(id)).count();
            score.outdated += usize::from(got.iter().any(|id| avoid.contains(id)));
            if want.is_empty() { continue; }
            let found = want.iter().all(|id| got.contains(id));
            score.found += usize::from(found);
            let first = got.first().is_some_and(|id| want.contains(id));
            score.first += usize::from(first);
            if !found || !first { eprintln!("{name}: {} missed {want:?}, got {got:?}", question["ask"]); }
        }
        eprintln!("{name}: found {}, first {}, extra {}, outdated {}", score.found, score.first, score.extra, score.outdated);
        score
    }
}

#[test]
fn ranking_finds_more_and_adds_fewer_unrelated_notes_on_the_recall_set() {
    let set = Set::new();
    let before = set.measure("before", |q| set.before(q));
    let after = set.measure("after", |q| set.after(q));
    // Measured: before 35 found, 26 first, 422 extra, 1 outdated. After 37, 29, 157, 0.
    assert!(after.found > before.found && after.first > before.first, "{} must beat {}", after.name, before.name);
    assert!(after.found >= 37 && after.first >= 29, "found {}, first {}", after.found, after.first);
    assert!(after.extra * 2 < before.extra, "{} unrelated notes against {}", after.extra, before.extra);
    assert_eq!(after.outdated, 0);
}

#[test]
fn two_rules_that_look_alike_both_reach_the_model_until_the_owner_replaces_one() {
    let set = Set::new();
    for (ask, both) in [
        ("What are the rules for deploying on Fridays?", ["deploy-billing", "deploy-web"]),
        ("Which ports do our databases use?", ["port-production", "port-staging"]),
        ("Which finish should I use on the lanterns?", ["finish-teal", "finish-jade"]),
    ] {
        // Newer first, and the prompt says to follow the newer one if they disagree.
        let found: Vec<_> = set.after(ask).into_iter().filter(|id| both.contains(&id.as_str())).collect();
        assert_eq!(found, both, "{ask}");
    }
    set.db.set_note_state("finish-jade", upkeep::NoteState::Replaced { by: "finish-teal".into() }).unwrap();
    let left = set.after("Which finish should I use on the lanterns?");
    assert!(left.contains(&"finish-teal".into()) && !left.contains(&"finish-jade".into()));
}
