//! Which folder a person means, and what is in it. Nothing here changes the disk except [`make`].
use crate::db::EvaDb;
use crate::projects::{self, FolderError, Home, Project};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A look at a folder stops here, so that a large one never holds up an answer.
const MOST_ENTRIES: usize = 2000;
const DEEPEST: usize = 4;
const LONGEST: Duration = Duration::from_millis(400);

const KINDS: [(&str, &str, &[&str]); 5] = [
    ("video", "videos", &["mp4", "mov", "mkv", "webm", "avi", "m4v"]),
    ("picture", "pictures", &["png", "jpg", "jpeg", "gif", "webp", "heic", "svg", "tif", "tiff", "bmp"]),
    ("sound file", "sound files", &["mp3", "wav", "m4a", "flac", "ogg", "aac"]),
    ("document", "documents", &["pdf", "doc", "docx", "ppt", "pptx", "xls", "xlsx", "odt", "txt", "md", "csv", "rtf", "pages", "key", "numbers"]),
    ("code file", "code files", &[
        "rs", "js", "ts", "jsx", "tsx", "py", "go", "java", "kt", "swift", "c", "h", "cpp", "cs", "rb", "php", "sh", "html", "css",
        "json", "toml", "yaml", "yml", "sql",
    ]),
];

#[derive(Debug, Clone)]
pub(super) struct Place {
    pub path: PathBuf,
    pub exists: bool,
    pub project: Option<Project>,
}

impl Place {
    /// Whether the project of this folder works only in the sandbox of the system, where Eva Native
    /// cannot work. That counts for every folder inside it.
    pub(super) fn sandboxed(&self, db: &EvaDb) -> Result<bool, String> {
        Ok(projects::projects_around(db, &self.path)?.iter().any(|p| p.sandbox_enabled))
    }
}

/// The words around a path that a model or a person leaves in: quotes and a slash at the end.
fn clean(raw: &str) -> &str {
    let text = raw.trim().trim_matches(['"', '\'', '`', '“', '”']).trim();
    if text.len() > 1 { text.trim_end_matches(['/', '\\']) } else { text }
}

fn known(db: &EvaDb, text: &str, path: Option<&Path>) -> Option<Project> {
    let all = projects::list_projects(db).unwrap_or_default();
    if let Some(found) = path.and_then(|path| all.iter().find(|p| Path::new(&p.folder) == path)) {
        return Some(found.clone());
    }
    let mut named = all.iter().filter(|p| p.name.eq_ignore_ascii_case(text));
    named.next().filter(|_| named.next().is_none()).cloned()
}

/// Folders beside which a new one may go: the home folder, then the one that holds most projects.
fn shelves(db: &EvaDb, home: &Home) -> Vec<PathBuf> {
    let mut counted: Vec<(PathBuf, usize)> = Vec::new();
    for project in projects::list_projects(db).unwrap_or_default() {
        let Some(parent) = Path::new(&project.folder).parent().map(Path::to_path_buf) else { continue };
        match counted.iter_mut().find(|(path, _)| *path == parent) {
            Some((_, count)) => *count += 1,
            None => counted.push((parent, 1)),
        }
    }
    counted.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let own = projects::expand("~", home).into_iter();
    own.chain(counted.into_iter().map(|(path, _)| path)).collect()
}

/// Find the folder that `raw` names: a project by its name, a path, or the name of a folder in the
/// home folder. A folder that is not there yet is one that [`make`] could create.
pub(super) fn find(db: &EvaDb, home: &Home, raw: &str) -> Result<Place, FolderError> {
    let text = clean(raw);
    if text.is_empty() {
        return Err(FolderError::Empty);
    }
    let bare = !text.starts_with('~') && !text.contains(['/', '\\']);
    let path = projects::expand(text, home)?;
    // A project may stand outside the home folder, because its owner added it at the computer.
    if let Some(project) = known(db, if bare { text } else { "" }, Some(&path)).filter(|p| p.folder_exists) {
        return Ok(Place { path: PathBuf::from(&project.folder), exists: true, project: Some(project) });
    }
    let shelves = if bare { shelves(db, home) } else { Vec::new() };
    for candidate in std::iter::once(path.clone()).chain(shelves.iter().map(|shelf| shelf.join(text))) {
        match projects::resolve_in_home(&candidate.to_string_lossy(), home) {
            Ok(found) => {
                projects::check_project_folder(&found, home, &db.data_dir())?;
                let project = known(db, "", Some(&found));
                return Ok(Place { path: found, exists: true, project });
            }
            Err(FolderError::Missing) => {}
            Err(other) => return Err(other),
        }
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    projects::check_new_name(&name)?;
    let parent = path.parent().ok_or(FolderError::Missing)?;
    let parent = projects::resolve_in_home(&parent.to_string_lossy(), home).map_err(|e| match e {
        FolderError::Missing => FolderError::NotAllowed(format!(
            "{} does not exist, and neither does the folder around it. Check the path.", home.short(&path)
        )),
        other => other,
    })?;
    let path = parent.join(name);
    projects::check_project_folder(&path, home, &db.data_dir())?;
    Ok(Place { path, exists: false, project: None })
}

/// Create the new folder that a card shows. It never touches one that is there.
pub(super) fn make(db: &EvaDb, home: &Home, path: &Path) -> Result<PathBuf, FolderError> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Err(FolderError::Missing);
    };
    projects::create_project_child(parent, name, home, &db.data_dir())
}

fn size(bytes: u64) -> String {
    const UNITS: [(&str, u64); 3] = [("GB", 1 << 30), ("MB", 1 << 20), ("KB", 1 << 10)];
    match UNITS.iter().find(|(_, unit)| bytes >= *unit) {
        Some((name, unit)) => {
            let value = bytes as f64 / *unit as f64;
            if value < 10.0 { format!("{} {name}", format!("{value:.1}").trim_end_matches(".0")) } else { format!("{value:.0} {name}") }
        }
        None => format!("{bytes} byte{}", if bytes == 1 { "" } else { "s" }),
    }
}

/// What is in a folder in a few words, such as "1 video, 35 MB". Names of files stay out of it, and
/// hidden files and links are not counted.
pub(super) fn summary(folder: &Path) -> String {
    let started = Instant::now();
    let (mut counts, mut other, mut bytes, mut seen) = ([0usize; KINDS.len()], 0usize, 0u64, 0usize);
    let mut open = vec![(folder.to_path_buf(), 0usize)];
    let mut more = false;
    'look: while let Some((folder, depth)) = open.pop() {
        let Ok(entries) = fs::read_dir(&folder) else {
            if depth == 0 {
                return "Eva cannot look into it".into();
            }
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MOST_ENTRIES || started.elapsed() > LONGEST {
                more = true;
                break 'look;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else { continue };
            if name.starts_with('.') || meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if depth < DEEPEST {
                    open.push((entry.path(), depth + 1));
                } else {
                    more = true;
                }
                continue;
            }
            bytes += meta.len();
            let ending = name.rsplit_once('.').map(|(_, end)| end.to_ascii_lowercase()).unwrap_or_default();
            match KINDS.iter().position(|(_, _, ends)| ends.contains(&ending.as_str())) {
                Some(kind) => counts[kind] += 1,
                None => other += 1,
            }
        }
    }
    let total = counts.iter().sum::<usize>() + other;
    if total == 0 {
        return if more { "a large folder" } else { "empty" }.into();
    }
    let mut parts: Vec<(usize, &str)> = KINDS.iter().zip(counts).filter(|(_, n)| *n > 0)
        .map(|((one, many, _), n)| (n, if n == 1 { *one } else { *many })).collect();
    parts.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    other += parts.iter().skip(3).map(|(n, _)| n).sum::<usize>();
    parts.truncate(3);
    if other > 0 {
        let word = match (parts.is_empty(), other) { (true, 1) => "file", (true, _) => "files", (_, 1) => "other file", _ => "other files" };
        parts.push((other, word));
    }
    let text = parts.iter().map(|(n, word)| format!("{n} {word}")).collect::<Vec<_>>().join(", ");
    format!("{}{text}, {}", if more { "more than " } else { "" }, size(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> (tempfile::TempDir, EvaDb, Home, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home = projects::canonicalize_clean(dir.path()).unwrap().join("home");
        fs::create_dir_all(home.join("films")).unwrap();
        let db = EvaDb::open(home.join(".eva-runtime/eva.db")).unwrap();
        (dir, db, Home::new(home.clone()), home)
    }

    #[test]
    fn a_folder_is_found_by_path_by_name_and_as_a_project() {
        let (_dir, db, home, root) = open();
        for raw in ["films", "~/films", "~/films/", "\"~/films\"", root.join("films").to_str().unwrap()] {
            let found = find(&db, &home, raw).unwrap();
            assert_eq!((found.path, found.exists), (root.join("films"), true), "{raw}");
        }
        // A project outside the home folder counts by its name and by its path. Other folders there do not.
        let outside = root.parent().unwrap().join("demo-repo");
        fs::create_dir_all(outside.join("inside")).unwrap();
        assert_eq!(find(&db, &home, outside.to_str().unwrap()).unwrap_err(), FolderError::OutsideHome);
        projects::add_project(&db, &outside, None).unwrap();
        for raw in ["Demo-Repo", outside.to_str().unwrap()] {
            assert_eq!(find(&db, &home, raw).unwrap().project.unwrap().name, "demo-repo", "{raw}");
        }
        assert_eq!(find(&db, &home, outside.join("inside").to_str().unwrap()).unwrap_err(), FolderError::OutsideHome);
    }

    #[test]
    fn a_new_folder_is_only_planned_and_only_where_projects_may_be() {
        let (_dir, db, home, root) = open();
        for (raw, path) in [("video-lab", "video-lab"), ("~/films/cuts", "films/cuts")] {
            let found = find(&db, &home, raw).unwrap();
            assert_eq!((found.path.clone(), found.exists), (root.join(path), false), "{raw}");
            assert!(!found.path.exists(), "looking creates nothing");
        }
        for raw in ["", "~", "~/.hidden", "../other", "~/no/such/place", "/", "~/.eva-runtime", "a:b"] {
            assert!(find(&db, &home, raw).is_err(), "{raw}");
        }
        let made = make(&db, &home, &root.join("video-lab")).unwrap();
        assert!(made.is_dir());
        assert!(make(&db, &home, &made).is_err(), "a folder that is there is never taken over");
    }

    #[test]
    fn a_folder_inside_a_sandboxed_project_is_in_the_sandbox_too() {
        let (_dir, db, home, root) = open();
        fs::create_dir_all(root.join("demo-coast/src")).unwrap();
        projects::add_project_with_sandbox(&db, &root.join("demo-coast"), None, true).unwrap();
        for (raw, sandboxed) in [("~/demo-coast", true), ("~/demo-coast/src", true), ("~/demo-coast/new", true), ("films", false), ("new", false)] {
            assert_eq!(find(&db, &home, raw).unwrap().sandboxed(&db), Ok(sandboxed), "{raw}");
        }
    }

    #[test]
    fn a_folder_is_described_without_the_names_of_its_files() {
        let (_dir, _db, _home, root) = open();
        let films = root.join("films");
        assert_eq!(summary(&films), "empty");
        fs::write(films.join("secret-plan.mp4"), vec![0; 3 << 20]).unwrap();
        assert_eq!(summary(&films), "1 video, 3 MB");
        fs::create_dir_all(films.join("notes/.git")).unwrap();
        fs::write(films.join("notes/a.md"), "a").unwrap();
        fs::write(films.join("notes/b.txt"), "b").unwrap();
        fs::write(films.join("notes/.git/c.rs"), "c").unwrap();
        fs::write(films.join("x.bin"), "x").unwrap();
        assert_eq!(summary(&films), "2 documents, 1 video, 1 other file, 3 MB");
        assert_eq!(size(1536), "1.5 KB");
    }
}
