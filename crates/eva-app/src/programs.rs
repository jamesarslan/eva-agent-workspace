//! The four programs inside the app: linking them for the terminal, replacing older ones, and
//! where the app itself has to be for that.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const PROGRAMS: [&str; 4] = ["eva", "eva-d", "wb", "eva-evals"];
/// `eva-d` starts it. Nobody needs it in a terminal, so it gets no link.
const EARS: &str = "eva-ears";

/// The app folder (`Eva.app`) around the folder of its programs.
pub fn app_folder(own: &Path) -> Option<PathBuf> {
    own.ancestors().nth(2).filter(|app| app.extension().is_some_and(|end| end == "app")).map(Path::to_path_buf)
}

/// A disk image, or the hidden folder from which macOS runs an app that nobody has moved yet.
/// An entry that points there is dead after the next restart.
pub fn moves_away(own: &Path) -> bool {
    own.starts_with("/Volumes") || own.components().any(|part| part.as_os_str() == "AppTranslocation")
}

/// `/Applications`, or the person's own when they may not write there.
pub fn applications(home: &Path) -> PathBuf {
    let shared = Path::new("/Applications");
    let probe = shared.join(".eva-may-write");
    if fs::File::create_new(&probe).is_ok() {
        let _ = fs::remove_file(probe);
        return shared.into();
    }
    home.join("Applications")
}

/// Copy the app into `folder`. The copy is complete before it takes the name, and an app that is
/// there already goes through `away` first. The person has opened this app and pressed "Move", so
/// the copy does not ask a second time whether it may open.
pub fn place(app: &Path, folder: &Path, away: &dyn Fn(&Path) -> Result<(), String>) -> Result<PathBuf, String> {
    let (new, there) = (folder.join(".Eva.app.new"), folder.join("Eva.app"));
    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    if new.exists() {
        fs::remove_dir_all(&new).map_err(|e| e.to_string())?;
    }
    let copied = std::process::Command::new("/usr/bin/ditto").arg("--noqtn").arg(app).arg(&new).status();
    if !copied.is_ok_and(|status| status.success()) {
        let _ = fs::remove_dir_all(&new);
        return Err(format!("The copy into {} failed.", folder.display()));
    }
    if there.exists() {
        away(&there)?;
    }
    fs::rename(&new, &there).map_err(|e| e.to_string())?;
    Ok(there)
}

/// Put links into `folder`. What is there already and no link of ours stays, and its name comes back.
#[cfg(unix)]
pub fn link(own: &Path, folder: &Path) -> io::Result<Vec<&'static str>> {
    fs::create_dir_all(folder)?;
    let mut kept = Vec::new();
    for name in PROGRAMS {
        let (from, to) = (own.join(name), folder.join(name));
        match fs::read_link(&to) {
            Ok(target) if target == from => continue,
            // A link into an Eva app that was somewhere else before.
            Ok(target) if target.parent().is_some_and(|dir| dir.ends_with("Eva.app/Contents/MacOS")) => fs::remove_file(&to)?,
            _ if to.symlink_metadata().is_ok() => {
                kept.push(name);
                continue;
            }
            _ => {}
        }
        std::os::unix::fs::symlink(from, to)?;
    }
    Ok(kept)
}

#[cfg(not(unix))]
pub fn link(_own: &Path, _folder: &Path) -> io::Result<Vec<&'static str>> {
    Err(io::Error::other("only on a Mac"))
}

/// Replace the programs in `folder` that are there, and keep each old one as `.previous`, as
/// `install.sh` does. The new file takes the name at once, so a program is never half written.
/// `eva-ears` comes along with `eva-d`, which looks for it beside itself.
pub fn replace(own: &Path, folder: &Path) -> io::Result<()> {
    let is_file = |path: &Path| path.symlink_metadata().is_ok_and(|file| file.is_file());
    let ears = is_file(&folder.join("eva-d")) && own.join(EARS).is_file();
    for name in PROGRAMS.into_iter().chain(ears.then_some(EARS)) {
        let to = folder.join(name);
        let there = is_file(&to);
        // A second try must not put the new program where the old one is kept.
        if (!there && name != EARS) || (there && fs::read(&to)? == fs::read(own.join(name))?) {
            continue;
        }
        let new = folder.join(format!(".{name}.new"));
        fs::copy(own.join(name), &new)?;
        if there {
            fs::rename(&to, folder.join(format!("{name}.previous")))?;
        }
        fs::rename(&new, &to)?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn folders() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (own, bin) = (dir.path().join("Eva.app/Contents/MacOS"), dir.path().join("bin"));
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(&bin).unwrap();
        for name in PROGRAMS {
            fs::write(own.join(name), format!("new {name}")).unwrap();
        }
        (dir, own, bin)
    }

    #[test]
    fn older_programs_are_kept_as_previous() {
        let (_dir, own, bin) = folders();
        fs::write(bin.join("eva"), "old").unwrap();
        fs::write(bin.join("eva-d"), "old").unwrap();
        replace(&own, &bin).unwrap();
        replace(&own, &bin).unwrap();
        let read = |name: &str| fs::read_to_string(bin.join(name)).unwrap_or_default();
        assert_eq!((read("eva").as_str(), read("eva.previous").as_str()), ("new eva", "old"));
        assert_eq!((read("eva-d").as_str(), read("eva-d.previous").as_str()), ("new eva-d", "old"));
        // What was not there is not added, and nothing is left over.
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 4);
        // Except the one that eva-d needs.
        fs::write(own.join(EARS), "ears").unwrap();
        replace(&own, &bin).unwrap();
        assert_eq!((read(EARS).as_str(), fs::read_dir(&bin).unwrap().count()), ("ears", 5));
        fs::write(own.join(EARS), "newer ears").unwrap();
        replace(&own, &bin).unwrap();
        assert_eq!((read(EARS).as_str(), read("eva-ears.previous").as_str()), ("newer ears", "ears"));
    }

    #[test]
    fn links_never_replace_a_program_of_the_person() {
        let (_dir, own, bin) = folders();
        fs::write(bin.join("wb"), "mine").unwrap();
        std::os::unix::fs::symlink("/elsewhere/Eva.app/Contents/MacOS/eva", bin.join("eva")).unwrap();
        assert_eq!(link(&own, &bin).unwrap(), ["wb"]);
        assert_eq!(link(&own, &bin).unwrap(), ["wb"]);
        assert_eq!(fs::read_to_string(bin.join("wb")).unwrap(), "mine");
        assert_eq!(fs::read_link(bin.join("eva")).unwrap(), own.join("eva"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_moved_app_takes_the_place_of_the_old_one() {
        let (dir, own, _) = folders();
        let (folder, trash) = (dir.path().join("Applications"), dir.path().join("trash"));
        let app = app_folder(&own).unwrap();
        let away = |old: &Path| fs::rename(old, &trash).map_err(|e| e.to_string());
        let there = place(&app, &folder, &away).unwrap();
        assert!(!trash.exists());
        fs::write(there.join("Contents/MacOS/eva"), "old").unwrap();
        assert_eq!(place(&app, &folder, &away).unwrap(), there);
        assert_eq!(fs::read_to_string(there.join("Contents/MacOS/eva")).unwrap(), "new eva");
        assert_eq!(fs::read_to_string(trash.join("Contents/MacOS/eva")).unwrap(), "old");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }

    #[test]
    fn a_disk_image_is_no_place_to_stay() {
        assert!(moves_away(Path::new("/Volumes/Eva/Eva.app/Contents/MacOS")));
        assert!(moves_away(Path::new("/private/var/folders/a/T/AppTranslocation/1/d/Eva.app/Contents/MacOS")));
        let own = Path::new("/Applications/Eva.app/Contents/MacOS");
        assert!(!moves_away(own));
        assert_eq!(app_folder(own).as_deref(), Some(Path::new("/Applications/Eva.app")));
        assert_eq!(app_folder(Path::new("/home/user/target/debug")), None);
    }
}
