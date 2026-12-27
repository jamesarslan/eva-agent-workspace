//! macOS counts an app as open when any copy of its program runs, also one without a window.
//! When a program starts the person's own Chrome or Edge like that, a click on a link or in the
//! Dock can go to that copy and open nothing. This check names the program behind it.
//!
//! Only a copy that says itself that it has no window (`--headless`) and that has a data folder
//! of its own counts as one that Eva may end.
use crate::{HostEnv, Os, Row, Status};
use std::path::Path;
use std::time::Duration;

pub const CHECK: &str = "hidden-browser";
const TITLE: &str = "Your own browser";
const APPS: [&str; 7] = [
    "Google Chrome", "Microsoft Edge", "Brave Browser", "Chromium", "Google Chrome Beta", "Google Chrome Dev", "Google Chrome Canary",
];
/// Who gives a data folder such a name, for a copy whose starter has ended.
const FOLDERS: [(&str, &str); 9] = [
    ("/agent-screens/", EVA), ("/eva-web-cdp-", EVA), ("/eva-screen-", EVA),
    ("/firecrawl-local-chrome-", "Firecrawl Local"), ("/omp-chrome-profile-", "OMP"),
    ("/playwright_chromiumdev_profile-", "Playwright"), ("/playwright-mcp", "Playwright"),
    ("/puppeteer_dev_chrome_profile-", "Puppeteer"), ("/chrome-devtools-mcp", "Chrome DevTools"),
];
const EVA: &str = "an earlier Eva";
/// Browsers keep the profiles of a person below this folder of their home.
const PERSONAL: &str = "/Library/Application Support/";
const SCRIPTS: [&str; 10] = ["node", "bun", "deno", "npx", "npm", "python", "ruby", "sh", "bash", "zsh"];

struct Process<'a> {
    pid: u32,
    parent: u32,
    started: String,
    command: &'a str,
}

/// One copy of the person's browser without a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Copy {
    pub pid: u32,
    started: String,
    app: &'static str,
    starter: String,
    /// The data folder it works in, when it names one.
    folder: Option<String>,
}

impl Copy {
    /// It has a data folder of its own, so ending it takes nothing from the person. `at` follows
    /// links, because some tools reach the person's own profile through one.
    fn own_data(&self, at: impl Fn(&str) -> Option<String>) -> bool {
        let strange = |folder: &str| folder.starts_with('/') && !folder.contains(PERSONAL);
        self.folder.as_deref().is_some_and(|folder| strange(folder) && at(folder).is_none_or(|real| strange(&real)))
    }
    pub fn end(&self) -> String {
        format!(
            "End the copy of {} without a window that {} started (process {}, {}). Your own windows, tabs and profile stay as they are.",
            self.app, self.starter, self.pid, self.started
        )
    }
}

fn processes(list: &str) -> Vec<Process<'_>> {
    let one = |line| {
        let mut rest: &str = line;
        let mut word = || {
            rest = rest.trim_start();
            let (word, left) = rest.split_once(' ')?;
            rest = left;
            Some(word)
        };
        let (pid, parent) = (word()?.parse().ok()?, word()?.parse().ok()?);
        let started = [word()?, word()?, word()?, word()?, word()?].join(" ");
        Some(Process { pid, parent, started, command: rest.trim() })
    };
    list.lines().filter_map(one).collect()
}

/// The app whose main program this is. The helpers of a browser lie in apps of their own.
fn app(command: &str, home: &str) -> Option<(&'static str, String)> {
    APPS.into_iter().find_map(|app| {
        let program = format!("/Applications/{app}.app/Contents/MacOS/{app}");
        let rest = command.strip_prefix(&program).or_else(|| command.strip_prefix(home)?.strip_prefix(&program))?;
        (rest.is_empty() || rest.starts_with(' ')).then(|| (app, rest.to_owned()))
    })
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The app a program belongs to. One that only names an app behind its own path is no app.
fn app_of(command: &str) -> Option<&str> {
    let (path, _) = command.split_once(".app/Contents/")?;
    (path.starts_with('/') && !path.contains(" /") && !path.contains(" -")).then(|| base(path))
}

/// The name of a program as its owner knows it: the app, or the script instead of its interpreter.
fn name(command: &str) -> String {
    if let Some(app) = app_of(command) {
        return app.to_owned();
    }
    let mut words = command.split_whitespace();
    let program = base(words.next().unwrap_or_default()).trim_start_matches('-');
    let runs = |name: &str| program.to_lowercase().trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') == name;
    let script = words.find(|word| !word.starts_with('-')).filter(|_| SCRIPTS.into_iter().any(runs));
    let Some(script) = script else { return program.to_owned() };
    // `…/node_modules/@demo/browser-tool/cli.js` is better known by its package.
    let package = script.rsplit_once("node_modules/").map(|(_, package)| package.trim_start_matches(".bin/"));
    match package {
        Some(package) => package.split('/').take(if package.starts_with('@') { 2 } else { 1 }).collect::<Vec<_>>().join("/"),
        None => base(script).to_owned(),
    }
}

/// The program that started it, and the app or terminal around that.
fn starter(all: &[Process<'_>], first: u32, folder: &str) -> String {
    let find = |pid| all.iter().find(|p| p.pid == pid && pid > 1);
    let Some(parent) = find(first) else {
        let known = FOLDERS.into_iter().find(|(part, _)| folder.contains(part));
        return known.map_or("a program that has ended since", |(_, name)| name).into();
    };
    let near = name(parent.command);
    let mut at = parent;
    for _ in 0..12 {
        let Some(next) = find(at.parent) else { break };
        at = next;
    }
    let far = name(at.command);
    if far == near || app_of(at.command).is_none() { near } else { format!("{near} in {far}") }
}

fn copies(list: &str, home: &str) -> Vec<Copy> {
    let all = processes(list);
    let found = all.iter().filter_map(|process| {
        let (app, rest) = app(process.command, home)?;
        let mut flags = rest.split(" --").skip(1);
        if !flags.clone().any(|flag| flag == "headless" || flag.starts_with("headless=") || flag.starts_with("headless ")) {
            return None;
        }
        let folder = flags.find_map(|flag| flag.strip_prefix("user-data-dir="));
        let starter = starter(&all, process.parent, folder.unwrap_or_default());
        Some(Copy { pid: process.pid, started: process.started.clone(), app, starter, folder: folder.map(str::to_owned) })
    });
    found.collect()
}

fn look(env: &dyn HostEnv) -> Option<Vec<Copy>> {
    let home = env.home_dir()?;
    // The person's own processes only, with dates in one spelling.
    let ps = ["/usr/bin/env", "LC_ALL=C", "/bin/ps", "-xwwo", "pid=,ppid=,lstart=,command="];
    match env.run(&ps, Duration::from_secs(5)) {
        (Some(0), list) => Some(copies(&list, home.to_str().filter(|home| Path::new(home).is_absolute())?)),
        _ => None,
    }
}

/// Where a data folder really is. `ps` shows no end of it, so an address can follow after a space.
fn real(folder: &str) -> Option<String> {
    let mut at = folder;
    loop {
        if let Ok(real) = Path::new(at).canonicalize() {
            return Some(real.to_string_lossy().into_owned());
        }
        at = at.rsplit_once(' ')?.0;
    }
}

/// The copies that Eva may end after a press of the person.
pub(crate) fn may_end(env: &dyn HostEnv) -> Vec<Copy> {
    look(env).unwrap_or_default().into_iter().filter(|copy| copy.own_data(real)).collect()
}

pub(crate) fn check(env: &dyn HostEnv) -> Vec<Row> {
    if env.os() != Os::Darwin {
        return Vec::new();
    }
    let Some(copies) = look(env) else {
        return vec![Row::new(CHECK, TITLE, Status::Skip, "Eva could not see which programs run.", "")];
    };
    let Some(first) = copies.first() else {
        return vec![Row::ok(CHECK, TITLE, "No program holds a copy of it without a window.")];
    };
    let mut starters: Vec<_> = copies.iter().map(|copy| copy.starter.as_str()).collect();
    starters.dedup();
    let app = first.app;
    let detail = format!(
        "A copy of {app} runs without a window, started by {}. macOS counts it as open, so {app} may not open for you and a link you click may do nothing.",
        starters.join(" and ")
    );
    let fix = if copies.iter().any(|copy| copy.own_data(real)) {
        "End that copy here, or close the program that started it.".to_owned()
    } else {
        // The starter may have ended, so the way out names the copy itself.
        let numbers: Vec<_> = copies.iter().map(|copy| copy.pid.to_string()).collect();
        format!(
            "Close the program that started it, or end process {} yourself in Activity Monitor. That copy may use your own profile, so Eva leaves it alone.",
            numbers.join(" and ")
        )
    };
    vec![Row::new(CHECK, TITLE, Status::Warn, detail, fix)]
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/demo";
    const CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

    fn found(lines: &[&str]) -> Vec<(u32, String, bool)> {
        let list: Vec<_> = lines.iter().map(|line| line.replacen(' ', " Wed Dec 23 01:29:02 2026 ", 2).replacen(" Wed Dec 23 01:29:02 2026 ", " ", 1)).collect();
        let linked = |folder: &str| (folder == "/tmp/linked").then(|| "/Users/demo/Library/Application Support/Google/Chrome".to_owned());
        copies(&list.join("\n"), HOME).into_iter().map(|c| (c.pid, c.starter.clone(), c.own_data(linked))).collect()
    }

    #[test]
    fn a_copy_without_a_window_is_named_by_the_program_that_started_it() {
        let app = "10 1 /Applications/Demo Desk.app/Contents/MacOS/Demo Desk";
        let node = "20 10 /usr/local/bin/node --no-warnings /home/x/node_modules/@demo/browser-tool/cli.js --isolated";
        let hidden = format!("30 20 {CHROME} --headless=new --user-data-dir=/tmp/demo profile/a about:blank");
        assert_eq!(found(&[app, node, &hidden]), [(30, "@demo/browser-tool in Demo Desk".into(), true)]);
        // From a terminal: the script, not Python.
        let python = "21 11 /usr/bin/python3.12 /srv/demo/check_pages.py";
        assert_eq!(found(&["11 1 -zsh", python, &hidden.replace("30 20", "30 21")])[0].1, "check_pages.py");
        // The starter has ended. The name of the data folder still tells who it was.
        let left = |folder: &str| found(&[&format!("30 1 {CHROME} --headless --user-data-dir=/tmp/{folder}")])[0].1.clone();
        assert_eq!(left("firecrawl-local-chrome-77-ab"), "Firecrawl Local");
        assert_eq!(left("demo"), "a program that has ended since");
        assert_eq!(left("eva-web-cdp-check-7-1"), EVA);
        // The browser stands in the command of many tools. That is not their name.
        let told = |command: &str| found(&[&format!("20 1 {command} --executable-path {CHROME}"), &hidden])[0].1.clone();
        assert_eq!(told("node /home/user/node_modules/demo-browser-tool/cli.js"), "demo-browser-tool");
        assert_eq!(told("/usr/local/bin/demo-tool"), "demo-tool");
        // An older Eva that still runs is no exception.
        let old = format!("30 20 {CHROME} --headless --user-data-dir=/tmp/data/agent-screens/ab/browser");
        assert_eq!(found(&["20 1 /usr/local/bin/eva-d", &old]), [(30, "eva-d".into(), true)]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_profile_is_followed_also_with_an_address_behind_it() {
        let dir = std::env::temp_dir().join(format!("eva-doctor-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let profile = dir.join("Library/Application Support/Demo Browser");
        std::fs::create_dir_all(&profile).unwrap();
        let link = dir.join("my link");
        std::os::unix::fs::symlink(&profile, &link).unwrap();
        for folder in [link.display().to_string(), format!("{} about:blank", link.display())] {
            assert!(real(&folder).unwrap().contains(PERSONAL), "{folder}");
        }
        assert_eq!(real("/nowhere/demo about:blank"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_window_and_the_own_profile_are_never_touched() {
        let eva = "20 1 /usr/local/bin/eva-d";
        let edge = CHROME.replace("Google Chrome", "Microsoft Edge");
        for line in [
            format!("30 1 {CHROME}"),
            format!("30 20 {CHROME} --user-data-dir=/tmp/demo"),
            format!("30 20 {CHROME} --user-data-dir=/tmp/demo --app=https://example.com/?q=--headless"),
            "30 20 /Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/153/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper --type=renderer --headless --user-data-dir=/tmp/demo".into(),
            "30 20 /tmp/chrome-headless-shell --headless --user-data-dir=/tmp/demo".into(),
        ] {
            assert_eq!(found(&[eva, &line]), [], "{line}");
        }
        // Without a data folder of its own, or in the person's: said, and left alone.
        for flags in [
            "--headless",
            "--headless --user-data-dir=/Users/demo/Library/Application Support/Microsoft Edge",
            "--headless --user-data-dir=/tmp/linked",
        ] {
            assert_eq!(found(&[eva, &format!("30 20 {edge} {flags}")]), [(30, "eva-d".into(), false)], "{flags}");
        }
    }
}
