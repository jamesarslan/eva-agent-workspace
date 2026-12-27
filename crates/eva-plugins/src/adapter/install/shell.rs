//! Google's test browsers, from the address where Google publishes them: the small one without a
//! window, and on a Mac the app for signing in. The archive must have the pinned size and checksum
//! before any of it is unpacked, and the unpacked files their own.
use super::{isolate, stopped, storage, Error, Progress, Step};
use crate::adapter::browser::{self, Build, Release};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const FAILED: &str = "Could not get the browser. Check the internet connection of the computer running Eva, then try again.";
const VERIFY: &str = "The downloaded browser is not the one Google published for this version, so Eva removed it. Try again.";
const LAUNCH: &str = "The small browser could not open a test page. On Linux, check that the libraries Chrome needs are installed. You can use a system browser instead.";
const NO_START: &str = "The browser for signing in does not start on this Mac, so Eva removed it. You can go on without it.";

/// Where the archive comes from, so tests need no internet.
pub(super) trait Source {
    fn open(&self, address: &str) -> Result<Box<dyn Read>, Error>;
}

struct Google;

impl Source for Google {
    fn open(&self, address: &str) -> Result<Box<dyn Read>, Error> {
        let answer = ureq::AgentBuilder::new()
            .https_only(true)
            .redirects(0)
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(30))
            .build()
            .get(address)
            .set("Accept-Encoding", "identity")
            .call()
            .ok()
            .filter(|answer| answer.status() == 200)
            .ok_or_else(|| Error::validation(FAILED))?;
        Ok(answer.into_reader())
    }
}

pub(super) fn install(release: &Release, dir: &Path, work: &Path, progress: &Progress) -> Result<(), Error> {
    install_from(&Google, release, dir, work, progress)?;
    progress.step(Step::Starting);
    start(release.build, dir, work)
}

/// Whether the browser starts here. The small one opens a page. The app would show a window for
/// that, so it only says its version.
fn start(build: &Build, dir: &Path, work: &Path) -> Result<(), Error> {
    let program = dir.join(build.cli);
    if build.name == browser::SHELL.name { probe(&program, work) } else { version(&program, work) }
}

fn install_from(source: &dyn Source, release: &Release, dir: &Path, work: &Path, progress: &Progress) -> Result<(), Error> {
    let archive = work.join("browser.zip");
    fetch(source, release, &archive, progress)?;
    progress.step(Step::Checking);
    unpack(&archive, release, &dir.join(release.build.parts().0), progress)?;
    // The unpacked copy alone is large. The rest of `work` goes when all is well.
    let _ = fs::remove_file(&archive);
    if !browser::verify(dir, release.build, release.files) {
        return Err(Error::validation(VERIFY));
    }
    Ok(())
}

/// Save the archive of `release` as `file`, only when it is exactly the pinned one.
fn fetch(source: &dyn Source, release: &Release, file: &Path, progress: &Progress) -> Result<(), Error> {
    let address = format!(
        "https://storage.googleapis.com/chrome-for-testing-public/{}/{platform}/{}-{platform}.zip",
        browser::PIN,
        release.build.name,
        platform = release.platform
    );
    let mut from = source.open(&address)?;
    let mut to = fs::File::create_new(file).map_err(storage)?;
    let (mut hash, mut left) = (Sha256::new(), release.bytes);
    let mut part = vec![0; 128 * 1024];
    loop {
        if progress.cancelled() {
            return Err(stopped());
        }
        let n = from.read(&mut part).map_err(|_| Error::validation(FAILED))?;
        if n == 0 {
            break;
        }
        left = left.checked_sub(n as u64).ok_or_else(|| Error::validation(VERIFY))?;
        hash.update(&part[..n]);
        to.write_all(&part[..n]).map_err(storage)?;
    }
    if left > 0 {
        return Err(Error::validation(FAILED));
    }
    if format!("{:x}", hash.finalize()) != release.archive {
        return Err(Error::validation(VERIFY));
    }
    Ok(())
}

/// The path of an entry below the archive's only folder, when it stays inside.
fn inside(name: &str, top: &str) -> Option<PathBuf> {
    let path = Path::new(name.strip_prefix(top)?.strip_prefix('/')?);
    let plain = !name.contains(['\\', ':', '\0'])
        && path.components().all(|part| matches!(part, Component::Normal(_)));
    plain.then(|| path.to_owned())
}

/// Unpack the one folder of the archive into `to`, which is new. Anything but plain files, folders
/// and the links Eva knows ends the installation.
fn unpack(archive: &Path, release: &Release, to: &Path, progress: &Progress) -> Result<(), Error> {
    let refused = || Error::validation(VERIFY);
    let Build { name, links, most_bytes, most_files, .. } = release.build;
    let file = fs::File::open(archive).map_err(storage)?;
    let mut zip = zip::ZipArchive::new(io::BufReader::new(file)).map_err(|_| refused())?;
    let top = format!("{name}-{}", release.platform);
    if zip.len() > *most_files {
        return Err(refused());
    }
    fs::create_dir(to).map_err(storage)?;
    let mut left = *most_bytes;
    // Made at the end, so that nothing is ever written through a link.
    let mut linked = Vec::new();
    for index in 0..zip.len() {
        if progress.cancelled() {
            return Err(stopped());
        }
        let mut entry = zip.by_index(index).map_err(|_| refused())?;
        let kind = entry.unix_mode().unwrap_or(0) & 0o170000;
        let link = kind == 0o120000;
        let expected = if entry.is_dir() { 0o040000 } else { 0o100000 };
        let name = entry.name().map_err(|_| refused())?.into_owned();
        let below = inside(&name, &top).filter(|_| kind == 0 || kind == expected || link).ok_or_else(refused)?;
        if link {
            let (_, target) = links.iter().find(|(link, _)| Path::new(link) == below).ok_or_else(refused)?;
            let mut said = String::new();
            entry.by_ref().take(1024).read_to_string(&mut said).map_err(|_| refused())?;
            if said != *target {
                return Err(refused());
            }
            linked.push((to.join(below), *target));
            continue;
        }
        let path = to.join(below);
        if entry.is_dir() {
            fs::create_dir_all(path).map_err(storage)?;
            continue;
        }
        fs::create_dir_all(path.parent().ok_or_else(refused)?).map_err(storage)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let runs = entry.unix_mode().is_some_and(|mode| mode & 0o100 != 0);
            options.mode(if runs { 0o700 } else { 0o600 });
        }
        let mut out = options.open(path).map_err(storage)?;
        // What the archive says about a size is not trusted.
        let written = io::copy(&mut entry.by_ref().take(left + 1), &mut out);
        left = written.ok().and_then(|n| left.checked_sub(n)).ok_or_else(refused)?;
    }
    linked.into_iter().try_for_each(|(path, target)| symlink(target, path)).map_err(storage)
}

#[cfg(unix)]
use std::os::unix::fs::symlink;

/// Nothing that Eva gets for another system has links.
#[cfg(not(unix))]
fn symlink(_: &str, _: PathBuf) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

fn version(exe: &Path, work: &Path) -> Result<(), Error> {
    let mut cmd = Command::new(exe);
    isolate(&mut cmd, work, work);
    cmd.env("CFFIXED_USER_HOME", work).arg("--version");
    // macOS looks through a new app before its first start.
    let deadline = Instant::now() + Duration::from_secs(60);
    let said = crate::vendor_cli::read_stdout(cmd, deadline, 1024).and_then(|b| String::from_utf8(b).ok());
    match said {
        Some(said) if said.split_whitespace().any(|word| word == browser::PIN) => Ok(()),
        _ => Err(Error::validation(NO_START)),
    }
}

fn probe(exe: &Path, work: &Path) -> Result<(), Error> {
    let mut cmd = Command::new(exe);
    isolate(&mut cmd, work, work);
    cmd.env("CFFIXED_USER_HOME", work)
        .args([
            "--headless",
            "--no-first-run",
            "--disable-background-networking",
            "--use-mock-keychain",
        ])
        .arg(format!(
            "--user-data-dir={}",
            work.join("profile").display()
        ))
        .args([
            "--dump-dom",
            "data:text/html,<title>EvaBrowserCheck</title>",
        ]);
    let deadline = Instant::now() + Duration::from_secs(20);
    let ok = crate::vendor_cli::read_stdout(cmd, deadline, 8192)
        .and_then(|b| String::from_utf8(b).ok())
        .is_some_and(|s| s.contains("<title>EvaBrowserCheck</title>"));
    if !ok {
        return Err(Error::validation(LAUNCH));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use zip::write::SimpleFileOptions;

    /// Plays the server that has the archive.
    struct Fake {
        bytes: Vec<u8>,
        asked: Mutex<Vec<String>>,
    }

    impl Source for Fake {
        fn open(&self, address: &str) -> Result<Box<dyn Read>, Error> {
            self.asked.lock().unwrap().push(address.into());
            Ok(Box::new(io::Cursor::new(self.bytes.clone())))
        }
    }

    fn sum(bytes: &[u8]) -> &'static str {
        format!("{:x}", Sha256::digest(bytes)).leak()
    }

    fn release(build: &'static Build, bytes: &[u8]) -> Release {
        Release { build, platform: "mac-arm64", files: "", archive: sum(bytes), bytes: bytes.len() as u64 }
    }

    #[test]
    fn only_the_pinned_archive_is_kept_and_it_comes_from_googles_address() {
        let dir = tempfile::tempdir().unwrap();
        let good = b"the published archive".to_vec();
        let get = |served: &[u8], name: &str, progress: &Progress| {
            let source = Fake { bytes: served.into(), asked: Mutex::default() };
            let result = fetch(&source, &release(&browser::SHELL, &good), &dir.path().join(name), progress);
            (result.map_err(|e| e.to_string()), source.asked.into_inner().unwrap())
        };
        let (result, asked) = get(&good, "good", &Progress::default());
        assert_eq!(result, Ok(()));
        assert_eq!(asked, ["https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.6/mac-arm64/chrome-headless-shell-mac-arm64.zip"]);
        assert_eq!(fs::read(dir.path().join("good")).unwrap(), good);
        // Another file of the same size, one byte more, and a connection that ended early.
        let mut other = good.clone();
        other[0] = b'T';
        assert_eq!(get(&other, "other", &Progress::default()).0, Err(VERIFY.into()));
        let longer = [good.as_slice(), b"!"].concat();
        assert_eq!(get(&longer, "longer", &Progress::default()).0, Err(VERIFY.into()));
        assert_eq!(get(&good[1..], "shorter", &Progress::default()).0, Err(FAILED.into()));
        let stop = Progress::default();
        stop.cancel();
        assert!(get(&good, "stopped", &stop).0.unwrap_err().contains("stopped"));
        // The app with windows comes from the same place.
        let source = Fake { bytes: good.clone(), asked: Mutex::default() };
        fetch(&source, &release(&browser::CHROME, &good), &dir.path().join("app"), &Progress::default()).unwrap();
        assert_eq!(source.asked.into_inner().unwrap(), ["https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.6/mac-arm64/chrome-mac-arm64.zip"]);
    }

    enum Entry<'a> {
        File(&'a str, u32),
        Link(&'a str, &'a str),
    }

    fn archive(dir: &Path, entries: &[Entry]) -> PathBuf {
        let file = dir.join("made.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&file).unwrap());
        for entry in entries {
            match entry {
                Entry::File(name, mode) => {
                    zip.start_file(*name, SimpleFileOptions::default().unix_permissions(*mode)).unwrap();
                    zip.write_all(name.as_bytes()).unwrap();
                }
                Entry::Link(name, to) => zip.add_symlink(*name, *to, SimpleFileOptions::default()).unwrap(),
            }
        }
        zip.finish().unwrap();
        file
    }

    #[test]
    fn nothing_leaves_the_folder_of_the_browser() {
        const TOP: &str = "chrome-headless-shell-mac-arm64/";
        let name = |end: &str| format!("{TOP}{end}");
        let (program, data) = (name("chrome-headless-shell"), name("resources/a.pak"));
        let dir = tempfile::tempdir().unwrap();
        let try_out = |to: &str, more: Option<Entry>| {
            let entries = [Entry::File(&program, 0o755), Entry::File(&data, 0o644)];
            let file = archive(dir.path(), &entries.into_iter().chain(more).collect::<Vec<_>>());
            unpack(&file, &release(&browser::SHELL, b""), &dir.path().join(to), &Progress::default()).map_err(|e| e.to_string())
        };
        assert_eq!(try_out("good", None), Ok(()));
        let good = dir.path().join("good");
        assert_eq!(fs::read_to_string(good.join("resources/a.pak")).unwrap(), data);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |name: &str| fs::metadata(good.join(name)).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode("chrome-headless-shell"), mode("resources/a.pak")), (0o700, 0o600));
        }
        for (number, bad) in ["../../outside", "../outside", "/outside", "a/../../outside", "a\\..\\outside", "C:outside"].iter().enumerate() {
            let full = name(bad);
            assert_eq!(try_out(&format!("bad{number}"), Some(Entry::File(&full, 0o644))), Err(VERIFY.into()), "{bad}");
        }
        assert_eq!(try_out("elsewhere", Some(Entry::File("another/file", 0o644))), Err(VERIFY.into()));
        assert_eq!(try_out("link", Some(Entry::Link(&name("link"), "/etc/hosts"))), Err(VERIFY.into()));
        let found = |folder: &Path| fs::read_dir(folder).unwrap().flatten().any(|e| e.file_name() == "outside");
        assert!(!found(dir.path()) && !found(dir.path().parent().unwrap()));
    }

    #[cfg(unix)]
    #[test]
    fn the_app_for_signing_in_has_the_known_links_and_no_other() {
        let build = &browser::CHROME;
        let (folder, program) = build.parts();
        let name = |end: &str| format!("chrome-mac-arm64/{end}");
        let framework = build.links[4].0.trim_end_matches("Current");
        let (main, data) = (name(program), name(&format!("{framework}{}/Resources/a.pak", browser::PIN)));
        let known: Vec<_> = build.links.iter().map(|(link, to)| (name(link), *to)).collect();
        let dir = tempfile::tempdir().unwrap();
        // The whole way but the last step, which starts the program.
        let get = |to: &str, links: &[(String, &str)]| {
            let mut entries = vec![Entry::File(&main, 0o755), Entry::File(&data, 0o644)];
            entries.extend(links.iter().map(|(link, to)| Entry::Link(link, to)));
            let bytes = fs::read(archive(dir.path(), &entries)).unwrap();
            let (home, work) = (dir.path().join(to), dir.path().join(to).join(".work"));
            fs::create_dir_all(&work).unwrap();
            // The checksum of files with these names and contents.
            let line = |name: &str, end: &str| format!("{}  {end}\n", sum(name.as_bytes()));
            let mut lines = [&main, &data].map(|name| line(name, name.strip_prefix("chrome-mac-arm64/").unwrap()));
            lines.sort_by(|a, b| a[64..].cmp(&b[64..]));
            let release = Release { files: sum(lines.concat().as_bytes()), ..release(build, &bytes) };
            let source = Fake { bytes, asked: Mutex::default() };
            install_from(&source, &release, &home, &work, &Progress::default()).map_err(|e| e.to_string())
        };
        assert_eq!(get("good", &known), Ok(()));
        let good = dir.path().join("good");
        assert!(browser::intact(&good, build, "") && !good.join(".work/browser.zip").exists());
        let through = good.join(folder).join(build.links[3].0).join("a.pak");
        assert_eq!(fs::read_to_string(through).unwrap(), data);

        let mut elsewhere = known.clone();
        elsewhere[2].1 = "/tmp";
        let more = [known.as_slice(), &[(name("link"), "Versions")]].concat();
        for (to, links) in [("elsewhere", elsewhere.as_slice()), ("missing", &known[1..]), ("more", &more)] {
            assert_eq!(get(to, links), Err(VERIFY.into()), "{to}");
        }
        // A link that leads elsewhere later is a damaged copy.
        let link = good.join(folder).join(build.links[2].0);
        fs::remove_file(&link).unwrap();
        assert!(!browser::intact(&good, build, ""));
        symlink("/tmp", link).unwrap();
        assert!(!browser::intact(&good, build, ""));

        // Trying it shows no window: the app only says its version, which must be the right one.
        let try_out = |build: &Build, said: &str| {
            use std::os::unix::fs::PermissionsExt;
            let program = good.join(build.cli);
            fs::create_dir_all(program.parent().unwrap()).unwrap();
            fs::write(&program, format!("#!/bin/sh\n[ $# = 1 ] && [ \"$1\" = --version ] && echo '{said}'\n")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            start(build, &good, &good.join(".work")).map_err(|e| e.to_string())
        };
        assert_eq!(try_out(build, &format!("Google Chrome for Testing {}", browser::PIN)), Ok(()));
        assert_eq!(try_out(build, "Google Chrome for Testing 1.2.3.4"), Err(NO_START.into()));
        assert_eq!(try_out(&browser::SHELL, browser::PIN), Err(LAUNCH.into()));
    }
}
