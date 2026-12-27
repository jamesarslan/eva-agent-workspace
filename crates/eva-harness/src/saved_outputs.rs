//! Command output and pictures of tools, kept next to a session file in a folder of its own.

use std::path::{Path, PathBuf};

use eva_files::{forget_copies, Picture};

use crate::message::ImageRef;

/// More than this and the oldest ones go.
const MOST_KEPT: usize = 32;
const MOST_PICTURES: usize = 64;

/// Where the outputs of the session in this file are kept.
pub(crate) fn outputs_folder(session_file: &Path) -> PathBuf {
    session_file.with_extension("outputs")
}

pub(crate) fn file_name(number: usize) -> String {
    format!("{number}.txt")
}

pub(crate) fn save_output(session_file: &Path, number: usize, text: &str) -> std::io::Result<()> {
    let folder = outputs_folder(session_file);
    create_private(&folder)?;
    std::fs::write(folder.join(file_name(number)), text)?;
    drop_others(&folder, number);
    Ok(())
}

/// Keep a picture that a tool showed in the message with this number. The file it came from can
/// change or go away while the conversation goes on.
pub(crate) fn save_picture(session_file: &Path, number: usize, at: usize, picture: &Picture) -> std::io::Result<ImageRef> {
    let folder = outputs_folder(session_file);
    create_private(&folder)?;
    let path = folder.join(format!("{number}-{at}.picture"));
    std::fs::write(&path, &picture.bytes)?;
    forget_copies(&path);
    let of_message = |file: &Path| -> Option<usize> { file.file_name()?.to_str()?.strip_suffix(".picture")?.split_once('-')?.0.parse().ok() };
    let mut kept: Vec<(usize, PathBuf)> = std::fs::read_dir(&folder)?.flatten().filter_map(|file| Some((of_message(&file.path())?, file.path()))).collect();
    kept.sort_unstable();
    let taken_back = kept.split_off(kept.partition_point(|(of, _)| *of <= number));
    let too_many = kept.len().saturating_sub(MOST_PICTURES);
    for (_, gone) in kept[..too_many].iter().chain(&taken_back) {
        let _ = std::fs::remove_file(gone);
        forget_copies(gone);
    }
    Ok(ImageRef { path, mime: picture.mime.into(), name: picture.name.clone(), pages: None })
}

pub(crate) fn create_private(folder: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// Keep the newest up to `number`. Higher ones are from a part of the session that was taken back.
fn drop_others(folder: &Path, number: usize) {
    let Ok(files) = std::fs::read_dir(folder) else { return };
    let mut numbers: Vec<usize> = files
        .flatten()
        .filter_map(|file| file.file_name().to_str()?.strip_suffix(".txt")?.parse().ok())
        .collect();
    numbers.sort_unstable();
    let taken_back = numbers.split_off(numbers.partition_point(|kept| *kept <= number));
    let too_old = numbers.len().saturating_sub(MOST_KEPT);
    for gone in numbers[..too_old].iter().chain(&taken_back) {
        let _ = std::fs::remove_file(folder.join(file_name(*gone)));
    }
}

fn is_safe_stem(stem: &str) -> bool {
    if stem.is_empty()
        || stem == "."
        || stem == ".."
        || stem.starts_with('.')
        || stem.ends_with('.')
        || stem.ends_with(' ')
        || stem.contains('/')
        || stem.contains('\\')
        || stem.contains(':')
        || stem.contains("..")
        || stem.chars().any(|c| c.is_control() || c == '\0')
    {
        return false;
    }
    let mut comps = Path::new(stem).components();
    matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none()
}

fn validate_session_file_path(session_file: &Path) -> std::io::Result<()> {
    if session_file.extension() != Some(std::ffi::OsStr::new("jsonl")) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("not a session file '{}'", session_file.display()),
        ));
    }
    let stem = session_file
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("invalid session file name '{}'", session_file.display()),
            )
        })?;
    if !is_safe_stem(stem) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("unsafe session file stem '{stem}'"),
        ));
    }
    if let Some(parent) = session_file.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Ok(meta) = std::fs::symlink_metadata(parent) {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("refusing to operate inside non-directory or symlink '{}'", parent.display()),
                ));
            }
        }
    }
    Ok(())
}

/// Total bytes on disk for a session file and everything kept next to it, without following links.
pub fn session_size(session_file: &Path) -> u64 {
    if validate_session_file_path(session_file).is_err() {
        return 0;
    }
    let file_len = |p: &Path| {
        std::fs::symlink_metadata(p)
            .ok()
            .filter(|m| !m.file_type().is_symlink() && m.file_type().is_file())
            .map_or(0, |m| m.len())
    };
    let main_len = match std::fs::symlink_metadata(session_file) {
        Ok(m) if !m.file_type().is_symlink() && m.file_type().is_file() => m.len(),
        _ => return 0,
    };
    let mut total = main_len;
    for beside in crate::session::BESIDE {
        total = total.saturating_add(file_len(&session_file.with_extension(beside)));
    }
    total = total.saturating_add(dir_size_no_links(&outputs_folder(session_file)));
    total = total.saturating_add(dir_size_no_links(&crate::kept::folder(session_file)));
    total
}

/// Recursively sum regular file sizes inside `dir`, never following symlinks (including `dir` itself).
pub fn dir_size_no_links(dir: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return 0 };
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut sum = 0u64;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            sum = sum.saturating_add(dir_size_no_links(&path));
        } else if ft.is_file() {
            if let Ok(m) = std::fs::symlink_metadata(&path) {
                if !m.file_type().is_symlink() && m.file_type().is_file() {
                    sum = sum.saturating_add(m.len());
                }
            }
        }
    }
    sum
}

/// Whether `dir` itself is a symlink or contains any symlink descendant. Returns `Ok(false)` if missing.
pub fn dir_has_symlink(dir: &Path) -> std::io::Result<bool> {
    let meta = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if meta.file_type().is_symlink() {
        return Ok(true);
    }
    if !meta.file_type().is_dir() {
        return Ok(false);
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            return Ok(true);
        }
        if ft.is_dir() && dir_has_symlink(&entry.path())? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Remove a single regular file without following symlinks.
/// Returns `Ok(bytes_freed)` (0 when already missing and `!must_exist`).
pub fn remove_file_no_links(path: &Path, must_exist: bool) -> std::io::Result<u64> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if !must_exist && e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    if meta.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing to remove symlink '{}'", path.display()),
        ));
    }
    if !meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing to remove non-file '{}'", path.display()),
        ));
    }
    let len = meta.len();
    std::fs::remove_file(path)?;
    Ok(len)
}

/// Recursively remove a real directory without following any symlinks.
/// Always returns `(bytes_actually_freed, result)`. Never touches symlink targets.
pub fn remove_dir_no_links(dir: &Path) -> (u64, std::io::Result<()>) {
    let meta = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (0, Ok(())),
        Err(e) => return (0, Err(e)),
    };
    if meta.file_type().is_symlink() {
        return (
            0,
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("refusing to remove symlink directory '{}'", dir.display()),
            )),
        );
    }
    if !meta.file_type().is_dir() {
        return (
            0,
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("refusing to remove non-directory '{}'", dir.display()),
            )),
        );
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return (0, Err(e)),
    };
    let mut freed = 0u64;
    let mut first_err: Option<std::io::Error> = None;
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                first_err.get_or_insert(e);
                continue;
            }
        };
        let path = entry.path();
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(e) => {
                first_err.get_or_insert(e);
                continue;
            }
        };
        if ft.is_symlink() {
            first_err.get_or_insert_with(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("refusing to follow symlink '{}'", path.display()),
                )
            });
            continue;
        }
        if ft.is_dir() {
            let (sub_freed, res) = remove_dir_no_links(&path);
            freed = freed.saturating_add(sub_freed);
            if let Err(e) = res {
                first_err.get_or_insert(e);
            }
        } else if ft.is_file() {
            match remove_file_no_links(&path, true) {
                Ok(n) => freed = freed.saturating_add(n),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        } else {
            first_err.get_or_insert_with(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("refusing to remove special file '{}'", path.display()),
                )
            });
        }
    }
    if first_err.is_none() {
        if let Err(e) = std::fs::remove_dir(dir) {
            if e.kind() != std::io::ErrorKind::NotFound {
                first_err = Some(e);
            }
        }
    }
    (
        freed,
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        },
    )
}

/// Delete a session file and everything kept next to it without following symlinks.
/// Returns `(bytes_actually_freed, deleted_main_file, result)`.
pub fn delete_session_file_report(session_file: &Path, include_lock: bool) -> (u64, bool, std::io::Result<()>) {
    if let Err(e) = validate_session_file_path(session_file) {
        return (0, false, Err(e));
    }
    let meta = match std::fs::symlink_metadata(session_file) {
        Ok(m) => m,
        Err(e) => return (0, false, Err(e)),
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return (
            0,
            false,
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("refusing to delete symlink or non-file '{}'", session_file.display()),
            )),
        );
    }
    // Pre-check associated sidecars and directories so a symlink trap fails before removing anything.
    for beside in crate::session::BESIDE {
        if !include_lock && beside == "lock" {
            continue;
        }
        let path = session_file.with_extension(beside);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() || !m.file_type().is_file() => {
                return (
                    0,
                    false,
                    Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("refusing to delete symlink or non-file sidecar '{}'", path.display()),
                    )),
                );
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return (0, false, Err(e)),
        }
    }
    let outputs = outputs_folder(session_file);
    let changes = crate::kept::folder(session_file);
    for dir in [&outputs, &changes] {
        match std::fs::symlink_metadata(dir) {
            Ok(m) if m.file_type().is_symlink() || !m.file_type().is_dir() => {
                return (
                    0,
                    false,
                    Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("refusing to delete symlink or non-directory '{}'", dir.display()),
                    )),
                );
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return (0, false, Err(e)),
        }
        match dir_has_symlink(dir) {
            Ok(true) => {
                return (
                    0,
                    false,
                    Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("refusing to walk symlink under '{}'", dir.display()),
                    )),
                );
            }
            Ok(false) => {}
            Err(e) => return (0, false, Err(e)),
        }
    }

    let main_freed = match remove_file_no_links(session_file, true) {
        Ok(n) => n,
        Err(e) => return (0, false, Err(e)),
    };
    let mut freed = main_freed;
    let mut first_err: Option<std::io::Error> = None;

    let (out_freed, out_res) = remove_dir_no_links(&outputs);
    freed = freed.saturating_add(out_freed);
    if let Err(e) = out_res {
        first_err.get_or_insert(e);
    }

    let (chg_freed, chg_res) = remove_dir_no_links(&changes);
    freed = freed.saturating_add(chg_freed);
    if let Err(e) = chg_res {
        first_err.get_or_insert(e);
    }

    for beside in crate::session::BESIDE {
        if !include_lock && beside == "lock" {
            continue;
        }
        match remove_file_no_links(&session_file.with_extension(beside), false) {
            Ok(n) => freed = freed.saturating_add(n),
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }

    (
        freed,
        true,
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        },
    )
}

/// Delete a session file with everything kept next to it.
pub fn delete_session_file(session_file: &Path) -> std::io::Result<()> {
    delete_session_file_report(session_file, true).2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_pictures_stay() {
        let dir = std::env::temp_dir().join(format!("eva-saved-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let session = dir.join("a.jsonl");
        let picture = Picture { name: "a.png".into(), mime: "image/png", bytes: b"demo".to_vec() };
        let copy = outputs_folder(&session).join("0-0.smaller.jpg");
        std::fs::create_dir_all(outputs_folder(&session)).unwrap();
        std::fs::write(&copy, "smaller").unwrap();
        let kept: Vec<ImageRef> = (0..MOST_PICTURES + 2).map(|number| save_picture(&session, number, 0, &picture).unwrap()).collect();
        assert!(!copy.exists(), "a copy goes with its picture");
        assert_eq!(kept.iter().filter(|image| image.path.is_file()).count(), MOST_PICTURES);
        assert!(!kept[1].path.is_file() && kept[2].path.is_file());
        // Two pictures of one message, after the last ones were taken back.
        save_picture(&session, 10, 0, &picture).unwrap();
        let second = save_picture(&session, 10, 1, &picture).unwrap();
        assert!(second.path.is_file() && kept[10].path.is_file() && !kept[11].path.is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_newest_outputs_stay_and_all_of_them_go_with_the_session() {
        let dir = std::env::temp_dir().join(format!("eva-saved-outputs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (session, other) = (dir.join("a.b.jsonl"), dir.join("a.jsonl"));
        std::fs::write(&session, "").unwrap();
        std::fs::write(&other, "").unwrap();
        save_output(&other, 1, "other").unwrap();
        for number in 1..=MOST_KEPT + 3 {
            save_output(&session, number * 2, "text").unwrap();
        }
        let folder = outputs_folder(&session);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), MOST_KEPT);
        assert!(!folder.join("6.txt").exists() && folder.join("8.txt").exists());
        save_output(&session, 5, "after the session was taken back").unwrap();
        assert!(folder.join("5.txt").exists() && !folder.join("8.txt").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        }

        delete_session_file(&session).unwrap();
        assert!(!session.exists() && !folder.exists());
        assert!(other.exists() && outputs_folder(&other).join("1.txt").exists());
        assert!(delete_session_file(&session).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn size_and_delete_never_follow_symlinks_or_touch_outside_targets() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!("eva-saved-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sessions = root.join("work-native");
        let outside = root.join("outside");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let outside_file = outside.join("keep.txt");
        let big = vec![b'x'; 8192];
        std::fs::write(&outside_file, &big).unwrap();

        // 1. Symlinked .jsonl file must report 0 size and refuse deletion without touching target.
        let link_session = sessions.join("ws_link.jsonl");
        symlink(&outside_file, &link_session).unwrap();
        assert_eq!(session_size(&link_session), 0);
        assert!(delete_session_file(&link_session).is_err());
        assert_eq!(std::fs::read(&outside_file).unwrap(), big);

        // 2. Real session with symlinked .outputs dir must exclude outside bytes and refuse delete.
        let s2 = sessions.join("ws_outlink.jsonl");
        std::fs::write(&s2, b"hello").unwrap();
        symlink(&outside, outputs_folder(&s2)).unwrap();
        assert_eq!(session_size(&s2), 5);
        let (freed, deleted_main, res) = delete_session_file_report(&s2, true);
        assert!(res.is_err() && !deleted_main && freed == 0);
        assert!(s2.exists(), "session should stay untouched when symlink pre-check fails");
        assert!(outside_file.exists(), "outside file must stay untouched");

        // 3. Real session with nested symlink inside .outputs must exclude outside bytes and refuse delete.
        let s3 = sessions.join("ws_nested.jsonl");
        std::fs::write(&s3, b"abcde").unwrap();
        let out3 = outputs_folder(&s3);
        std::fs::create_dir_all(&out3).unwrap();
        std::fs::write(out3.join("1.txt"), b"123").unwrap();
        symlink(&outside, out3.join("escape")).unwrap();
        assert_eq!(session_size(&s3), 8);
        let (freed, deleted_main, res) = delete_session_file_report(&s3, true);
        assert!(res.is_err() && !deleted_main && freed == 0);
        assert!(s3.exists() && outside_file.exists());

        // 4. remove_dir_no_links on a dir with a real file + a symlink deletes only the real file,
        // reports its exact byte count, returns Err, and never touches outside.
        let partial = root.join("partial");
        std::fs::create_dir_all(&partial).unwrap();
        std::fs::write(partial.join("real.txt"), b"0123456789").unwrap();
        symlink(&outside, partial.join("escape")).unwrap();
        let (freed, res) = remove_dir_no_links(&partial);
        assert!(res.is_err());
        assert_eq!(freed, 10);
        assert!(!partial.join("real.txt").exists());
        assert!(outside_file.exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
