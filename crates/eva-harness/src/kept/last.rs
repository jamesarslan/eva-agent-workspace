//! Summary and net diff of the current change of a session, for the Undo button on the page.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::checks;
use super::stand::{inside_path, Stand};
use super::undo::{self, Back, Taken, Undone};
use super::{chain_is_noop, checksum, follows, index, is_deleted, rows, Before, Kept, KeptChange, KeptRow, Rows, LARGEST};

const MOST_FILES: usize = 100;
const MOST_TOTAL_ROWS: usize = 2_000;

const CHANGED_NOTE: &str = "Somebody changed this file since then. These are the lines as Eva changed them.";
const NOT_KEPT_NOTE: &str = "The lines of this change were not kept.";
const NOT_TEXT_NOTE: &str = "This is not a text file.";
const LINE_ENDS_NOTE: &str = "Only the ends of lines changed.";

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastChange {
    pub id: String,
    pub answer: String,
    pub undone: bool,
    pub files: Vec<ChangedFile>,
    pub more_files: usize,
    pub total: usize,
    pub back: usize,
    pub partly: usize,
    pub left: usize,
    pub added: u32,
    pub removed: u32,
    pub tests: Tests,
    pub missed: Vec<String>,
    pub working: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChangedFile {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub new_file: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub partly: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<KeptRow>,
    #[serde(skip_serializing_if = "is_zero")]
    pub more: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Why an undo or redo left this file as it is.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub stays: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tests {
    pub passed: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub line: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub why: String,
}

impl Kept {
    /// The newest change of this session (the latest undo if one exists, else the last kept turn).
    /// Takes no lock and writes nothing.
    pub fn last_change(&self, session: &str, root: &Path, lines: bool) -> Option<LastChange> {
        let folder = self.folder.as_deref()?;
        let (undone, Undone { entries, files: taken, stays }) = current_group(folder)?;
        let turn = entries.iter().map(|change| change.turn).max()?;
        let highest = entries.iter().map(|change| change.number).max()?;
        let id = change_id(session, turn, highest);
        let answer = entries
            .iter()
            .rev()
            .find_map(|change| (!change.answer.is_empty()).then(|| change.answer.clone()))
            .unwrap_or_default();

        let mut missed = Vec::new();
        for entry in &entries {
            for msg in &entry.missed {
                if !missed.contains(msg) {
                    missed.push(msg.clone());
                }
            }
        }

        let mut paths: Vec<&Path> = Vec::new();
        for change in &entries {
            if !paths.contains(&change.file.as_path()) {
                paths.push(&change.file);
            }
        }

        // First build summaries across ALL files so total/back/partly/left and sorting cover
        // every file, not only the first 100 listed.
        let mut built: Vec<(ChangedFile, Vec<&KeptChange>)> = Vec::new();
        for file in paths {
            let group: Vec<&KeptChange> = entries.iter().filter(|change| change.file == file).collect();
            let Some(mut changed) = build_summary(folder, root, &group, undone, &taken) else {
                continue;
            };
            apply_status(&mut changed, &group, undone, &taken, &stays);
            built.push((changed, group));
        }

        if built.is_empty() {
            return None;
        }

        let total = built.len();
        let (mut back, mut partly, mut left) = (0usize, 0usize, 0usize);
        let (mut added, mut removed) = (0u32, 0u32);
        for (changed, _) in &built {
            added = added.saturating_add(changed.added);
            removed = removed.saturating_add(changed.removed);
            if undone {
                if !changed.stays.is_empty() {
                    left += 1;
                } else if changed.partly {
                    partly += 1;
                } else {
                    back += 1;
                }
            }
        }

        // After an undo, list stayed and partly undone files first so they are never hidden behind
        // the 100-file cap.
        if undone {
            built.sort_by_key(|(changed, _)| {
                if !changed.stays.is_empty() {
                    0u8
                } else if changed.partly {
                    1u8
                } else {
                    2u8
                }
            });
        }

        let more_files = total.saturating_sub(MOST_FILES);
        built.truncate(MOST_FILES);

        let mut files = Vec::with_capacity(built.len());
        let mut rows_left = MOST_TOTAL_ROWS;
        for (mut changed, group) in built {
            if lines {
                fill_lines(folder, root, &group, undone, &taken, &mut changed);
                if changed.rows.len() > rows_left {
                    changed.more += changed.rows.len() - rows_left;
                    changed.rows.truncate(rows_left);
                }
                rows_left = rows_left.saturating_sub(changed.rows.len());
            }
            files.push(changed);
        }

        Some(LastChange {
            id,
            answer,
            undone,
            files,
            more_files,
            total,
            back,
            partly,
            left,
            added,
            removed,
            tests: checks::verdict(folder, turn, highest),
            missed,
            working: false,
        })
    }
}

/// Whether it is undone, and what belongs to it.
fn current_group(folder: &Path) -> Option<(bool, Undone)> {
    if let Some(last) = undo::undone(folder).pop() {
        return Some((true, last));
    }
    let mut entries = index(folder);
    let turn = entries.iter().map(|change| change.turn).max()?;
    entries.retain(|change| change.turn == turn);
    Some((false, Undone { entries, files: Vec::new(), stays: Vec::new() }))
}

fn change_id(session: &str, turn: u64, highest: u64) -> String {
    checksum(format!("{session}\n{turn}\n{highest}").as_bytes())[..16].to_string()
}

fn is_unkept_new(change: &KeptChange) -> bool {
    change.by_command && change.change.new_file && change.before == Before::NotKept
}

/// Summary (counts and flags, without diff rows) for one file. `None` when net change is zero.
fn build_summary(
    folder: &Path,
    root: &Path,
    group: &[&KeptChange],
    undone: bool,
    taken: &[Taken],
) -> Option<ChangedFile> {
    let (first, last) = (*group.first()?, *group.last()?);
    if chain_is_noop(group) {
        return None;
    }
    let deleted = is_deleted(last);
    let new_file = !deleted && (first.before == Before::Nothing || first.change.new_file);
    let mut file = ChangedFile { path: last.change.path.clone(), new_file, deleted, ..ChangedFile::default() };

    if let Some((added, removed)) = last.net {
        (file.added, file.removed) = (added, removed);
        return Some(file);
    }

    // Fallback when `net` was not recorded (e.g. older index or broken chain).
    file.added = group.iter().fold(0, |sum, change| sum.saturating_add(change.change.added));
    file.removed = group.iter().fold(0, |sum, change| sum.saturating_add(change.change.removed));
    if group.len() == 1 {
        return Some(file);
    }
    if follows(group) {
        let before = read_before(folder, first);
        let after = read_after(folder, root, last, deleted, undone, taken);
        if let (Some(before), Some(after)) = (before, after) {
            if before.same_content(&after) {
                return None;
            }
            if matches!(before, Stand::Link(_) | Stand::Other)
                || matches!(after, Stand::Link(_) | Stand::Other)
                || [before.bytes(), after.bytes()].into_iter().flatten().any(|b| b.contains(&0))
            {
                (file.added, file.removed) = (0, 0);
            } else {
                let text = |stand: &Stand| String::from_utf8_lossy(stand.bytes().unwrap_or_default()).into_owned();
                let diff = rows(&text(&before), &text(&after));
                let count = |sign| diff.iter().filter(|row| row.sign == sign).count() as u32;
                (file.added, file.removed) = (count('+'), count('-'));
            }
        }
    }
    Some(file)
}

fn apply_status(
    changed: &mut ChangedFile,
    group: &[&KeptChange],
    undone: bool,
    taken: &[Taken],
    stays: &[Back],
) {
    let Some(last) = group.last().copied() else { return };
    if undone {
        if let Some(left) = stays.iter().find(|left| left.path == changed.path) {
            changed.stays.clone_from(&left.stays);
            changed.unsure = left.unsure;
            changed.partly = left.partly;
        } else if let Some(done) = taken.iter().find(|t| t.back.path == changed.path || t.file == last.file) {
            changed.partly = done.back.partly;
        }
    } else {
        changed.unsure = group.iter().any(|change| change.long);
        if last.before != Before::NotKept && !last.note.is_empty() {
            changed.stays.clone_from(&last.note);
        }
    }
}

/// Populate `rows`, `more`, `note`, and exact counts for a listed file when `lines == true`.
fn fill_lines(
    folder: &Path,
    root: &Path,
    group: &[&KeptChange],
    undone: bool,
    taken: &[Taken],
    file: &mut ChangedFile,
) {
    let (Some(first), Some(last)) = (group.first().copied(), group.last().copied()) else { return };
    let deleted = is_deleted(last);
    let before = read_before(folder, first);
    let after = read_after(folder, root, last, deleted, undone, taken);

    let is_binary = [&before, &after]
        .into_iter()
        .flatten()
        .filter_map(Stand::bytes)
        .any(|bytes| bytes.contains(&0));
    if is_binary {
        (file.added, file.removed) = (0, 0);
        file.note = NOT_TEXT_NOTE.into();
        return;
    }

    if let (true, Some(before), Some(after)) = (follows(group), &before, &after) {
        if matches!(before, Stand::Link(_) | Stand::Other) || matches!(after, Stand::Link(_) | Stand::Other) {
            (file.added, file.removed) = (0, 0);
            return;
        }
        let text = |stand: &Stand| String::from_utf8_lossy(stand.bytes().unwrap_or_default()).into_owned();
        let diff = rows(&text(before), &text(after));
        let count = |sign| diff.iter().filter(|row| row.sign == sign).count() as u32;
        (file.added, file.removed) = (count('+'), count('-'));
        if diff.is_empty() && !before.same_content(after) {
            file.note = LINE_ENDS_NOTE.into();
        } else {
            file.rows = diff;
        }
        return;
    }

    // One side is not known, or somebody changed the file in between: the lines as written down.
    (file.rows, file.more) = kept_rows(folder, group);
    file.note = if file.rows.is_empty() { NOT_KEPT_NOTE } else { CHANGED_NOTE }.into();
}

fn read_before(folder: &Path, first: &KeptChange) -> Option<Stand> {
    match &first.before {
        Before::Nothing => Some(Stand::Nothing),
        Before::Link(target) => Some(Stand::Link(target.clone())),
        Before::Kept(number) => std::fs::read(folder.join(format!("{number}.before")))
            .ok()
            .filter(|bytes| checksum(bytes) == first.was)
            .map(|bytes| Stand::File(bytes, None)),
        Before::NotKept => None,
    }
}

fn read_after(
    folder: &Path,
    root: &Path,
    last: &KeptChange,
    deleted: bool,
    undone: bool,
    taken: &[Taken],
) -> Option<Stand> {
    if deleted {
        return Some(Stand::Nothing);
    }
    if is_unkept_new(last) {
        return None;
    }
    let resolved = inside_path(root, &last.file);
    if undone {
        if let Some(found) = taken
            .iter()
            .find(|item| item.file == last.file || resolved.as_deref() == Some(item.file.as_path()))
        {
            if found.gone {
                return Some(Stand::Nothing);
            }
            if let Some(target) = &found.after_link {
                let stand = Stand::Link(target.clone());
                return (stand.checksum() == last.is).then_some(stand);
            }
            let number = found.after?;
            return std::fs::read(folder.join(format!("{number}.after")))
                .ok()
                .filter(|bytes| checksum(bytes) == last.is)
                .map(|bytes| Stand::File(bytes, None));
        }
    }
    let real = resolved?;
    let stand = Stand::at_max(&real, LARGEST).ok()??;
    if stand.is_other() {
        return None;
    }
    (stand.checksum() == last.is).then_some(stand)
}

fn kept_rows(folder: &Path, group: &[&KeptChange]) -> (Vec<KeptRow>, usize) {
    let (mut out, mut more) = (Vec::new(), 0usize);
    for change in group {
        let Ok(bytes) = std::fs::read(folder.join(format!("{}.rows", change.number))) else { continue };
        let Ok(saved) = serde_json::from_slice::<Rows>(&bytes) else { continue };
        out.extend(saved.rows);
        more += saved.more;
    }
    (out, more)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Place {
        base: PathBuf,
        root: PathBuf,
        session: PathBuf,
        kept: Kept,
    }

    impl Place {
        fn new(name: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let base = std::env::temp_dir().join(format!("eva-kept-last-{name}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let root = base.join("demo-repo");
            std::fs::create_dir_all(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let session = base.join("one.jsonl");
            let kept = Kept::beside(&session);
            Self { base, root, session, kept }
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn id_stays_the_same_through_undo_redo_and_reload_and_rows_work_after_undo() {
        let p = Place::new("id-rows");
        std::fs::write(p.root.join("a.rs"), "one\ntwo\n").unwrap();
        let kept = p.kept.clone().for_answer("turn-7");
        kept.write(1, "c1", &p.root.join("a.rs"), "a.rs", "one\nmid\n").unwrap();
        kept.write(1, "c2", &p.root.join("a.rs"), "a.rs", "one\nthree\nfour\n").unwrap();

        let before = kept.last_change("sess-1", &p.root, true).unwrap();
        let expected_id = checksum(b"sess-1\n1\n2")[..16].to_string();
        assert_eq!(before.id, expected_id);
        assert_eq!(before.answer, "turn-7");
        assert!(!before.undone);
        assert_eq!((before.added, before.removed), (2, 1));
        assert_eq!(before.files[0].rows.iter().filter(|r| r.sign == '+').count(), 2);
        assert_eq!(before.files[0].rows.iter().filter(|r| r.sign == '-').count(), 1);
        assert!(before.files[0].note.is_empty());

        kept.undo(&p.root, None, false, &|_| false).unwrap();
        assert_eq!(std::fs::read_to_string(p.root.join("a.rs")).unwrap(), "one\ntwo\n");
        let after_undo = Kept::beside(&p.session).last_change("sess-1", &p.root, true).unwrap();
        assert_eq!(after_undo.id, expected_id);
        assert!(after_undo.undone);
        assert_eq!(after_undo.files[0].rows, before.files[0].rows);
        assert_eq!((after_undo.added, after_undo.removed), (2, 1));

        kept.redo(&p.root, false).unwrap();
        let after_redo = Kept::beside(&p.session).last_change("sess-1", &p.root, true).unwrap();
        assert_eq!(after_redo.id, expected_id);
        assert!(!after_redo.undone);
        assert_eq!(after_redo.files[0].rows, before.files[0].rows);

        // Without lines, rows stay empty.
        let summary = after_redo_summary(&p);
        assert!(summary.files[0].rows.is_empty() && summary.id == expected_id);
    }

    fn after_redo_summary(p: &Place) -> LastChange {
        Kept::beside(&p.session).last_change("sess-1", &p.root, false).unwrap()
    }

    #[test]
    fn changed_by_hand_binary_no_net_diff_and_caps() {
        // File changed by hand falls back to kept rows with note.
        let p = Place::new("hand");
        std::fs::write(p.root.join("a.rs"), "one\n").unwrap();
        p.kept.write(1, "c1", &p.root.join("a.rs"), "a.rs", "two\n").unwrap();
        std::fs::write(p.root.join("a.rs"), "hand\n").unwrap();
        let got = p.kept.last_change("s", &p.root, true).unwrap();
        assert_eq!(got.files[0].note, CHANGED_NOTE);
        assert!(!got.files[0].rows.is_empty());

        // Without saved .rows, note says lines were not kept.
        let _ = std::fs::remove_file(super::super::folder(&p.session).join("1.rows"));
        let got = p.kept.last_change("s", &p.root, true).unwrap();
        assert_eq!(got.files[0].note, NOT_KEPT_NOTE);
        assert!(got.files[0].rows.is_empty());

        // Binary file has zero counts, no rows, and not-text note.
        let pb = Place::new("bin");
        std::fs::write(pb.root.join("pic.bin"), [0u8, 1, 2]).unwrap();
        pb.kept.write(1, "c1", &pb.root.join("pic.bin"), "pic.bin", "text").unwrap();
        let got = pb.kept.last_change("s", &pb.root, true).unwrap();
        assert_eq!((got.files[0].added, got.files[0].removed), (0, 0));
        assert!(got.files[0].rows.is_empty() && got.files[0].note == NOT_TEXT_NOTE);

        // Edited and reverted in the same turn has no net difference -> None.
        let pn = Place::new("noop");
        std::fs::write(pn.root.join("x.rs"), "same\n").unwrap();
        pn.kept.write(1, "c1", &pn.root.join("x.rs"), "x.rs", "diff\n").unwrap();
        pn.kept.write(1, "c2", &pn.root.join("x.rs"), "x.rs", "same\n").unwrap();
        assert_eq!(pn.kept.last_change("s", &pn.root, false), None);
        assert_eq!(pn.kept.last_change("s", &pn.root, true), None);

        // File count cap (100) and total row cap (2,000).
        let pc = Place::new("caps");
        for i in 0..105 {
            let name = format!("f{i:03}.txt");
            let text = if i < 2 {
                (0..1200).map(|n| format!("line {n}\n")).collect::<String>()
            } else {
                "one\n".to_string()
            };
            pc.kept.write(1, &format!("c{i}"), &pc.root.join(&name), &name, &text).unwrap();
        }
        let got = pc.kept.last_change("s", &pc.root, true).unwrap();
        assert_eq!(got.files.len(), 100);
        assert_eq!(got.more_files, 5);
        assert_eq!(got.added, 2 * 1200 + 103);
        let total_rows: usize = got.files.iter().map(|f| f.rows.len()).sum();
        assert_eq!(total_rows, 2_000);
        assert_eq!(got.files[1].rows.len(), 800);
        assert_eq!(got.files[1].more, 400);
        assert_eq!(got.files[2].rows.len(), 0);
        assert_eq!(got.files[2].more, 1);
        assert_eq!(got.total, 105);
        assert_eq!((got.back, got.partly, got.left, got.working), (0, 0, 0, false));
    }

    #[test]
    fn net_counts_noop_after_hand_edit_line_ends_and_undo_sorting_over_100() {
        // Three edits in one turn, then edited by hand -> net is still +1 -1, not +3 -3.
        let p = Place::new("net-hand");
        std::fs::write(p.root.join("a.rs"), "a\n").unwrap();
        p.kept.write(1, "c1", &p.root.join("a.rs"), "a.rs", "b\n").unwrap();
        p.kept.write(1, "c2", &p.root.join("a.rs"), "a.rs", "c\n").unwrap();
        p.kept.write(1, "c3", &p.root.join("a.rs"), "a.rs", "d\n").unwrap();
        std::fs::write(p.root.join("a.rs"), "hand\n").unwrap();
        let lc = p.kept.last_change("s", &p.root, false).unwrap();
        assert_eq!((lc.files[0].added, lc.files[0].removed), (1, 1));
        assert_eq!((lc.added, lc.removed), (1, 1));

        // Self-reverted chain stays absent even after the person edits the file since.
        let pn = Place::new("noop-hand");
        std::fs::write(pn.root.join("x.rs"), "a\nb\n").unwrap();
        pn.kept.write(1, "c1", &pn.root.join("x.rs"), "x.rs", "x\ny\n").unwrap();
        pn.kept.write(1, "c2", &pn.root.join("x.rs"), "x.rs", "a\nb\n").unwrap();
        std::fs::write(pn.root.join("x.rs"), "hand\n").unwrap();
        assert_eq!(pn.kept.last_change("s", &pn.root, false), None);
        assert_eq!(pn.kept.last_change("s", &pn.root, true), None);

        // Only line ends changed -> note set when lines are requested.
        let pe = Place::new("line-ends");
        std::fs::write(pe.root.join("e.txt"), "one\r\ntwo\r\n").unwrap();
        pe.kept.write(1, "c1", &pe.root.join("e.txt"), "e.txt", "one\ntwo\n").unwrap();
        let lc = pe.kept.last_change("s", &pe.root, true).unwrap();
        assert!(lc.files[0].rows.is_empty());
        assert_eq!(lc.files[0].note, "Only the ends of lines changed.");

        // Over 100 files: stayed and partly files sort first after undo, and totals count all 105.
        let ps = Place::new("sort-105");
        for i in 0..105 {
            let name = format!("f{i:03}.txt");
            std::fs::write(ps.root.join(&name), "v0\n").unwrap();
            ps.kept.write(1, &format!("c{i}"), &ps.root.join(&name), &name, "v1\n").unwrap();
        }
        // f103 changed by hand -> stays; f104 edited in between -> partly undone.
        std::fs::write(ps.root.join("f103.txt"), "hand\n").unwrap();
        std::fs::write(ps.root.join("f104.txt"), "between\n").unwrap();
        ps.kept.write(1, "c104b", &ps.root.join("f104.txt"), "f104.txt", "v2\n").unwrap();

        ps.kept.undo(&ps.root, None, false, &|_| false).unwrap();
        let lc = ps.kept.last_change("s", &ps.root, false).unwrap();
        assert_eq!((lc.total, lc.more_files, lc.back, lc.partly, lc.left), (105, 5, 103, 1, 1));
        assert_eq!(lc.files[0].path, "f103.txt");
        assert!(!lc.files[0].stays.is_empty());
        assert_eq!(lc.files[1].path, "f104.txt");
        assert!(lc.files[1].partly && lc.files[1].stays.is_empty());
    }
}
