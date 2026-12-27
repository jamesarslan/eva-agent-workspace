//! Everything the first drawing needs. It comes from Eva's own folder alone: a project folder on a
//! network drive that is gone would hold the program for minutes.

use super::last::{self, Last};
use crate::full_access::Standing;
use crate::terminal::Wishes;
use std::path::{Path, PathBuf};

/// The files of this computer. The test looks which ones are read.
pub(crate) trait Files {
    fn read(&self, file: &Path) -> Option<String>;
}

pub(crate) struct Disk;

impl Files for Disk {
    fn read(&self, file: &Path) -> Option<String> {
        std::fs::read_to_string(file).ok()
    }
}

pub(crate) struct Seed {
    pub(crate) data: PathBuf,
    pub(crate) folder: PathBuf,
    pub(crate) wishes: Wishes,
    pub(crate) last: Last,
    /// Whether the person chose full access as the start here.
    pub(crate) full_access: bool,
}

impl Seed {
    pub(crate) fn read(files: &dyn Files, data: &Path, settings: &Path, folder: PathBuf) -> Self {
        let settings = files.read(settings).and_then(|text| text.parse::<toml::Table>().ok());
        Self {
            wishes: Wishes::read(data, settings.as_ref()),
            full_access: Standing::read(settings.as_ref()).chosen(files.read(&data.join("full-access.json")).as_deref()).begins(&folder),
            last: Last::of(files.read(&last::file(data)).as_deref()),
            data: data.to_path_buf(),
            folder,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Watched(PathBuf, RefCell<Vec<PathBuf>>);

    impl Files for Watched {
        fn read(&self, file: &Path) -> Option<String> {
            assert!(file.starts_with(&self.0), "{} is read before the first drawing", file.display());
            self.1.borrow_mut().push(file.to_path_buf());
            Some("{ broken = [".into())
        }
    }

    #[test]
    fn the_first_drawing_reads_three_files_of_eva_and_none_of_the_project() {
        let data = Path::new("/data");
        let files = Watched(data.into(), RefCell::default());
        let seed = Seed::read(&files, data, &data.join("settings.toml"), "/project".into());
        assert_eq!(files.1.into_inner(), [data.join("settings.toml"), data.join("full-access.json"), data.join("terminal/last.json")]);
        assert!(seed.last.is_new() && seed.wishes.on("art"), "broken files are like none");
    }
}
