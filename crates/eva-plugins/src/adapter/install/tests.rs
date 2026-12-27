//! Installations with programs of this test instead of a package manager.
use super::*;
use crate::adapter::Installing;
use std::sync::atomic::{AtomicUsize, Ordering};

fn package(megabytes: Option<u64>) -> Package {
    Package { pin: "fixture@1", lock: "{}", cli: "bin/tool", megabytes }
}

/// Runs a small shell script where the package manager would run.
struct Script(&'static str);

impl Installer for Script {
    fn install(&self, package: &Package, dir: &Path, progress: &Progress) -> Result<(), Error> {
        fs::create_dir_all(dir.join(".work/cache")).unwrap();
        fs::create_dir(dir.join("bin")).unwrap();
        fs::write(dir.join(package.cli), "fixture").unwrap();
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", self.0]);
        isolate(&mut shell, dir, &dir.join(".work"));
        run(&mut shell, Instant::now() + Duration::from_secs(30), progress, "It failed.")?;
        progress.step(Step::Starting);
        Ok(())
    }
}

fn until(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < end, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn copies(root: &Path) -> usize {
    fs::read_dir(root).unwrap().flatten().filter(|item| item.path().is_dir()).count()
}

#[test]
fn an_installation_says_what_is_on_the_disk_and_never_a_size_it_does_not_know() {
    let home = tempfile::tempdir().unwrap();
    // The cache of the package manager is as large again, and is not kept.
    let parts = "dd if=/dev/zero of=part bs=1048576 count=3 && cp part .work/cache/ && touch ready && sleep 30";
    for (known, shown) in [(Some(9), Some(9)), (Some(2), None), (None, None)] {
        let (package, progress) = (package(known), Progress::default());
        let root = package.folder(home.path());
        std::thread::scope(|scope| {
            let done = scope.spawn(|| publish(&package, home.path(), &Script(parts), true, &progress, || Ok(())));
            let ready = || fs::read_dir(&root).is_ok_and(|mut dirs| dirs.any(|dir| dir.is_ok_and(|dir| dir.path().join("ready").exists())));
            until("the parts", ready);
            until("a new count", || progress.report().megabytes == 3);
            assert_eq!(progress.report(), Installing { step: Step::Getting, megabytes: 3, of_megabytes: shown, stopping: false });
            progress.cancel();
            assert!(progress.report().stopping);
            assert!(done.join().unwrap().is_err());
        });
        assert_eq!(copies(&root), 0);
    }
}

#[test]
fn stopping_ends_every_program_and_removes_only_the_unfinished_folder() {
    let home = tempfile::tempdir().unwrap();
    let package = package(None);
    let root = package.folder(home.path());
    publish(&package, home.path(), &Script("true"), false, &Progress::default(), || Ok(())).unwrap();
    let before = package.installed(home.path()).unwrap();
    let other = root.join("notes");
    fs::create_dir(&other).unwrap();

    // What the script starts in the background would go on writing here.
    let trace = home.path().join("trace");
    let script = format!("(while :; do echo on >> '{}'; sleep 0.05; done) & wait", trace.display());
    let (script, progress) = (Script(Box::leak(script.into_boxed_str())), Progress::default());
    std::thread::scope(|scope| {
        let done = scope.spawn(|| publish(&package, home.path(), &script, true, &progress, || Ok(())));
        until("the program", || trace.exists());
        assert_eq!(copies(&root), 3);
        progress.cancel();
        let error = done.join().unwrap().unwrap_err();
        assert!(error.to_string().contains("was stopped"), "{error}");
    });
    let written = fs::metadata(&trace).unwrap().len();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(fs::metadata(&trace).unwrap().len(), written, "a program went on");
    assert_eq!(copies(&root), 2);
    assert!(other.is_dir());
    assert_eq!(package.installed(home.path()), Some(before), "a repair that was stopped keeps what worked");
}

#[test]
fn a_stop_in_the_last_moment_does_not_switch_to_the_new_copy() {
    let home = tempfile::tempdir().unwrap();
    let (package, progress, asked) = (package(None), Progress::default(), AtomicUsize::new(0));
    let verify = || {
        asked.fetch_add(1, Ordering::SeqCst);
        progress.cancel();
        Ok(())
    };
    assert!(publish(&package, home.path(), &Script("true"), false, &progress, verify).is_err());
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(package.installed(home.path()), None);
    assert_eq!(copies(&package.folder(home.path())), 0);
}
