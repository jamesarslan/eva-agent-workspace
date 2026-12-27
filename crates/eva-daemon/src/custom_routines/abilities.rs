//! Honest capability summary and pre-save warning for custom routines.
//!
//! One daemon-side function derives what a custom routine can and cannot do from the real agent,
//! config, schedule, browser and plugin facts, and flags instructions that ask for a folder/path
//! or command that the routine does not have.

use super::{chain, get_record, watch, Browser, ScheduleKind};
use crate::config::{EvaConfig, PluginSelection};
use crate::db::EvaDb;
use crate::harness_chat::PluginLoader;
use serde::{Deserialize, Serialize};

/// Inputs describing a routine before (or after) it is saved.
#[derive(Clone, Debug)]
pub struct RoutineScope<'a> {
    pub agent: &'a str,
    pub prompt: &'a str,
    pub schedule_kind: ScheduleKind,
    pub schedule_on: Option<&'a str>,
    pub plugins: &'a [String],
    pub sites: &'a [String],
    pub browser: Browser,
    /// For a brand-new agent staged by Chat setup before it exists in SQLite.
    pub new_agent_internet: Option<bool>,
    /// For a brand-new agent staged by Chat setup before it exists in SQLite.
    pub new_agent_keeps_signins: Option<bool>,
}

impl Default for RoutineScope<'_> {
    fn default() -> Self {
        Self {
            agent: "eva",
            prompt: "",
            schedule_kind: ScheduleKind::Manual,
            schedule_on: None,
            plugins: &[],
            sites: &[],
            browser: Browser::Own,
            new_agent_internet: None,
            new_agent_keeps_signins: None,
        }
    }
}

/// What a routine can and cannot do, plus whether its instruction asks for something it lacks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineCapabilities {
    /// One plain-language note stating what this routine cannot and can do.
    pub note: String,
    /// True when the instruction names a folder/path or asks to run a command/tests it cannot.
    pub warning: bool,
    /// Whether this routine sees a folder of the user's (configured agent workspace or watched folder).
    pub has_folder: bool,
    /// Whether this routine can run commands (always false for unattended custom routines).
    pub can_run_commands: bool,
}

/// Derive one honest capability notice from the daemon's real settings for this routine.
///
/// Every custom routine executes through Eva's read-only unattended harness (`eva-turns`),
/// regardless of `chat_engine`, project settings, or Work trust grants: it never runs commands or
/// edits files, and it only sees a folder of the user's when `[agents.<id>].workspace` is
/// configured in `eva.toml` or when the schedule watches a project folder (`new_files`).
pub fn describe(
    cfg: Option<&EvaConfig>,
    db: &EvaDb,
    scope: &RoutineScope<'_>,
    plugin_loader: Option<&dyn PluginLoader>,
) -> RoutineCapabilities {
    let is_new_agent = scope.new_agent_internet.is_some();
    let agent_id = match scope.agent.trim() {
        "" => "eva",
        other => other,
    };
    let prefs = if is_new_agent {
        None
    } else {
        crate::agent_spaces::load(db, agent_id).ok().flatten()
    };

    let configured_workspace = if is_new_agent {
        None
    } else {
        cfg.and_then(|c| {
            let raw = c.agents.get(agent_id)?.workspace.as_deref()?.trim();
            if raw.is_empty() {
                return None;
            }
            c.agent_workspace_path(agent_id, &db.data_dir()).ok()
        })
    };
    let watches_folder = scope.schedule_kind == ScheduleKind::NewFiles;
    let watched_folder = watches_folder
        .then(|| {
            scope
                .schedule_on
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(watch::place)
        })
        .flatten();
    let workspace_place = configured_workspace
        .as_ref()
        .map(|p| watch::place(&p.to_string_lossy()));

    let has_folder = configured_workspace.is_some() || watches_folder;
    let can_run_commands = false;

    // Mirror `run_routine_harness_turn_with_env` privacy and internet rules.
    let given_private = watches_folder
        || (scope.schedule_kind == ScheduleKind::AfterRoutine
            && scope
                .schedule_on
                .and_then(|id| get_record(db, id).ok().flatten())
                .is_some_and(|up| chain::reads_private(db, &up)));
    let keeps_signins = scope
        .new_agent_keeps_signins
        .unwrap_or_else(|| prefs.as_ref().is_some_and(|p| p.options.keeps_signins()));
    let sites_private =
        !scope.sites.is_empty() && (scope.browser != Browser::Own || keeps_signins);
    let private = given_private || sites_private;

    let web_enabled = cfg.map_or(true, |c| c.web.enabled);
    let agent_internet = scope
        .new_agent_internet
        .unwrap_or_else(|| crate::agent_spaces::may_use_internet(prefs.as_ref()));
    let can_read_web = web_enabled && !private && agent_internet;

    let can_read_sites = !scope.sites.is_empty()
        && scope.browser != Browser::Ended
        && (scope.browser == Browser::MyChrome
            || scope.new_agent_keeps_signins.is_some()
            || prefs
                .as_ref()
                .is_some_and(|p| p.options.screen != crate::agent_spaces::Screen::Off));

    let has_allowed_plugins = plugins_available(
        db,
        if is_new_agent { "" } else { agent_id },
        prefs.as_ref(),
        scope.plugins,
        plugin_loader,
    );

    let first = if let Some(place) = &workspace_place {
        format!("This routine can read files in {place}, but it cannot change files or run commands.")
    } else if watches_folder {
        match watched_folder.as_deref() {
            Some(place) => format!(
                "This routine gets new and changed files from {place}, has no other folder of yours, and cannot run commands."
            ),
            None => "This routine gets new and changed files from its watched folder, has no other folder of yours, and cannot run commands.".to_string(),
        }
    } else {
        "This routine has no folder of yours and cannot run commands.".to_string()
    };

    let mut can: Vec<&'static str> = Vec::new();
    if can_read_web {
        can.push("read the web");
    }
    if can_read_sites {
        can.push("read the listed websites");
    }
    if has_allowed_plugins {
        can.push("use the chosen apps");
    }

    let second = if can.is_empty() {
        if has_folder {
            "It can write you an answer.".to_string()
        } else {
            "It can only read its own workspace and write you an answer.".to_string()
        }
    } else {
        can.push("write you an answer");
        format!("It can {}.", join_plain(&can))
    };

    let (asks_folder, explicit_paths, asks_command) = inspect_instruction(scope.prompt);
    let allowed_raw = configured_workspace
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| {
            watches_folder
                .then(|| scope.schedule_on.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned))
                .flatten()
        });
    let allowed_place = workspace_place.as_deref().or(watched_folder.as_deref());
    let folder_mismatch = if !has_folder {
        asks_folder
    } else if !explicit_paths.is_empty() {
        explicit_paths
            .iter()
            .any(|p| !path_matches_allowed(p, allowed_raw.as_deref(), allowed_place))
    } else {
        false
    };
    let warning = folder_mismatch || (asks_command && !can_run_commands);

    RoutineCapabilities {
        note: format!("{first} {second}"),
        warning,
        has_folder,
        can_run_commands,
    }
}

fn plugins_available(
    db: &EvaDb,
    agent_id: &str,
    prefs: Option<&crate::agent_spaces::Preferences>,
    plugins: &[String],
    plugin_loader: Option<&dyn PluginLoader>,
) -> bool {
    if plugins.is_empty() || prefs.is_some_and(|p| p.archived) {
        return false;
    }
    let allowed_by_agent: Vec<String> = plugins
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .filter(|id| {
            prefs
                .and_then(|p| p.options.tools.as_ref())
                .is_none_or(|scope| scope.accounts.iter().any(|a| a.as_str() == *id))
        })
        .map(str::to_string)
        .collect();
    if allowed_by_agent.is_empty() {
        return false;
    }
    let selection = crate::agent_spaces::audience::limit(
        PluginSelection::Accounts(allowed_by_agent.clone()),
        &db.data_dir(),
        agent_id,
        None,
    );
    match plugin_loader {
        Some(loader) => loader.list_candidates(&selection).iter().any(|c| !c.my_chrome),
        None => allowed_by_agent
            .iter()
            .any(|id| selection.allows_account(id)),
    }
}

fn join_plain(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_string(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn normalize_path_cmp(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn path_matches_allowed(
    mentioned: &str,
    allowed_raw: Option<&str>,
    allowed_place: Option<&str>,
) -> bool {
    let m = normalize_path_cmp(mentioned);
    if m.is_empty() {
        return true;
    }
    for allowed in [allowed_raw, allowed_place].into_iter().flatten() {
        let a = normalize_path_cmp(allowed);
        if a.is_empty() {
            continue;
        }
        if m == a || m.starts_with(&format!("{a}/")) {
            return true;
        }
    }
    false
}

/// Whether the request names a folder, which paths it names, and whether it asks for a command.
/// It only decides how strongly the note is shown: the note itself is always there.
fn inspect_instruction(text: &str) -> (bool, Vec<String>, bool) {
    const FOLDER: [&str; 9] =
        ["folder", "folders", "directory", "directories", "repo", "repository", "disk", "desktop", "downloads"];
    const COMMAND: [&str; 12] = [
        "command", "commands", "script", "scripts", "shell", "terminal", "bash", "cargo", "npm", "pytest", "tests", "ssh",
    ];
    const RUNS: [&str; 3] = ["run", "runs", "execute"];
    let (mut paths, mut folder, mut command, mut after_run) = (Vec::new(), false, false, false);
    for raw in text.split_whitespace() {
        let word = raw.trim_matches(|c: char| "\"'`()[]<>,;:!?".contains(c)).trim_end_matches('.');
        let low = word.to_ascii_lowercase();
        if is_path(&low) {
            folder = true;
            paths.push(word.to_owned());
        }
        folder |= FOLDER.contains(&low.as_str());
        let file = low.ends_with(".sh") || low.ends_with(".py") || low.ends_with(".ps1");
        command |= after_run && (COMMAND.contains(&low.as_str()) || file);
        // "Run the tests", "run a shell command": up to the end of the sentence.
        after_run = (after_run || RUNS.contains(&low.as_str())) && !raw.ends_with(['.', '!', '?']);
    }
    (folder, paths, command)
}

/// `~/notes`, `/home/user/notes`, `./notes` or `C:\notes`, and never the address of a page.
fn is_path(word: &str) -> bool {
    let bytes = word.as_bytes();
    word == "~"
        || ["~/", "~\\", "./", "../"].iter().any(|start| word.starts_with(start))
        || (word.starts_with('/') && !word.starts_with("//") && word.len() > 1)
        || (bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AgentConfig;
    use uuid::Uuid;

    fn temp_db() -> (std::path::PathBuf, EvaDb) {
        let dir = std::env::temp_dir().join(format!("eva-cr-ab-{}", Uuid::new_v4().simple()));
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn default_agent_reports_no_folder_no_commands_and_warns_on_path_or_command() {
        let (dir, db) = temp_db();
        let cfg = EvaConfig::default();

        // Plain web/summary request -> quiet line, no warning.
        let quiet = describe(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent: "eva",
                prompt: "Summarize the top headlines on https://example.com/news",
                schedule_kind: ScheduleKind::Daily,
                ..Default::default()
            },
            None,
        );
        assert_eq!(
            quiet.note,
            "This routine has no folder of yours and cannot run commands. It can read the web and write you an answer."
        );
        assert!(!quiet.warning);
        assert!(!quiet.has_folder);
        assert!(!quiet.can_run_commands);

        // Naming a folder/path -> warning stands out.
        let path_warn = describe(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent: "eva",
                prompt: "Tell me what is on my todo list in ~/notes",
                schedule_kind: ScheduleKind::Daily,
                ..Default::default()
            },
            None,
        );
        assert_eq!(path_warn.note, quiet.note);
        assert!(path_warn.warning, "expected warning for ~/notes");

        // Asking to run tests / commands -> warning stands out.
        for prompt in [
            "Run the tests and tell me what broke",
            "Run cargo test and summarize failures",
            "Run a shell command to check disk space",
            "Execute backup.sh",
            "Tell me what changed in the local repo",
        ] {
            let cmd_warn = describe(
                Some(&cfg),
                &db,
                &RoutineScope {
                    agent: "eva",
                    prompt,
                    schedule_kind: ScheduleKind::Daily,
                    ..Default::default()
                },
                None,
            );
            assert!(cmd_warn.warning, "expected warning for: {prompt}");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agent_capabilities_reflect_workspace_internet_sites_plugins_and_watched_folder() {
        let (dir, db) = temp_db();
        let ws = dir.join("notes");
        std::fs::create_dir_all(&ws).unwrap();

        let mut cfg = EvaConfig::default();
        cfg.agents.insert(
            "forge".into(),
            AgentConfig {
                workspace: Some(ws.display().to_string()),
                ..Default::default()
            },
        );

        // Agent with configured workspace: has_folder is true, still cannot run commands.
        let with_ws = describe(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent: "forge",
                prompt: &format!("Read todo items in {}", ws.display()),
                schedule_kind: ScheduleKind::Daily,
                ..Default::default()
            },
            None,
        );
        assert!(with_ws.has_folder);
        assert!(!with_ws.can_run_commands);
        assert!(!with_ws.warning, "path matches configured workspace");
        assert!(with_ws.note.contains("can read files in "));
        assert!(with_ws.note.contains("cannot change files or run commands"));
        assert!(with_ws.note.contains("read the web and write you an answer"));

        // Still warns if it asks for a different folder or to run tests!
        let other_folder = describe(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent: "forge",
                prompt: "Read ~/other-folder/todo.md",
                schedule_kind: ScheduleKind::Daily,
                ..Default::default()
            },
            None,
        );
        assert!(other_folder.warning);
        let with_tests = describe(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent: "forge",
                prompt: "Run the unit tests",
                schedule_kind: ScheduleKind::Daily,
                ..Default::default()
            },
            None,
        );
        assert!(with_tests.warning);

        // Agent with internet turned off (and no sites/plugins) cannot read the web.
        db.open_conn()
            .unwrap()
            .execute(
                "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('scout',1,'k',0,0,'{\"internet\":false}')",
                [],
            )
            .unwrap();
        let offline = describe(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent: "scout",
                prompt: "Write a short summary",
                schedule_kind: ScheduleKind::Manual,
                ..Default::default()
            },
            None,
        );
        assert_eq!(
            offline.note,
            "This routine has no folder of yours and cannot run commands. It can only read its own workspace and write you an answer."
        );

        // Routine with MyChrome sites is private (no web search/reader) and lists websites.
        let sites = vec!["mail.example.com".to_string()];
        let chrome_sites = describe(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent: "eva",
                prompt: "Summarize new mail",
                schedule_kind: ScheduleKind::Daily,
                sites: &sites,
                browser: Browser::MyChrome,
                ..Default::default()
            },
            None,
        );
        assert_eq!(
            chrome_sites.note,
            "This routine has no folder of yours and cannot run commands. It can read the listed websites and write you an answer."
        );

        // Routine with plugins chosen includes apps.
        let plugins = vec!["github-work".to_string()];
        let with_plugins = describe(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent: "eva",
                prompt: "Summarize open pull requests",
                schedule_kind: ScheduleKind::EveryHours,
                plugins: &plugins,
                ..Default::default()
            },
            None,
        );
        assert_eq!(
            with_plugins.note,
            "This routine has no folder of yours and cannot run commands. It can read the web, use the chosen apps and write you an answer."
        );

        // Watched folder routine (`new_files`) is private (no web) and names its watched folder.
        let watched = describe(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent: "eva",
                prompt: "Summarize each new note",
                schedule_kind: ScheduleKind::NewFiles,
                schedule_on: Some("~/inbox"),
                ..Default::default()
            },
            None,
        );
        assert!(watched.has_folder);
        assert!(!watched.warning);
        assert_eq!(
            watched.note,
            "This routine gets new and changed files from ~/inbox, has no other folder of yours, and cannot run commands. It can write you an answer."
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn urls_and_after_run_phrases_do_not_trigger_false_warnings() {
        let (dir, db) = temp_db();
        let cfg = EvaConfig::default();

        for prompt in [
            "Read https://example.com/releases and note anything new",
            "Check example.org/changelog for updates",
            "Read its report and tell me what went wrong",
            "Summarize today's meetings and unread mail",
            "Give me a yes/no answer on whether the site changed",
            "Check open/closed pull requests in demo-repo",
        ] {
            let caps = describe(
                Some(&cfg),
                &db,
                &RoutineScope {
                    agent: "eva",
                    prompt,
                    schedule_kind: ScheduleKind::Daily,
                    ..Default::default()
                },
                None,
            );
            assert!(!caps.warning, "unexpected warning for: {prompt}");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
