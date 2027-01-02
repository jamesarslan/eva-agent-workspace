//! `eva batteries`: what Eva can use on this computer, what is missing for it, and one step that
//! gets what needs no sign-in and can take it away again. The list says
//! the same as the plugins, the health checks and the settings, because it asks them.

mod here;
mod guide;
pub(crate) mod sculta;
mod searxng;
mod firecrawl;

pub(crate) use here::DRIVER as BROWSER_DRIVER;

use crate::{confirm_yes_no, emit_error, out_line, print_json, Style};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;

#[derive(Subcommand)]
pub(crate) enum BatteriesAction {
    /// See examples, setup needs and where information goes. No live checks.
    Show {
        /// A name from the list, balanced or all. Leave empty for a short guide.
        #[arg(value_name = "NAME")]
        names: Vec<String>,
    },
    /// Install missing tools that need no sign-in. Use `try` for live checks.
    Install {
        /// Their names, balanced, or all.
        #[arg(required = true, value_name = "NAME")]
        names: Vec<String>,
        /// Do not ask before the download.
        #[arg(long, short)]
        yes: bool,
    },
    /// Test ready tools. With no names this can contact search engines, websites and plugins.
    Try {
        #[arg(value_name = "NAME")]
        names: Vec<String>,
    },
    /// Take away what `eva batteries install` brought. Everything else stays.
    Remove {
        /// Their names, balanced, or all.
        #[arg(required = true, value_name = "NAME")]
        names: Vec<String>,
        /// Do not ask before.
        #[arg(long, short)]
        yes: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Ready,
    Missing,
    /// It is here, and wants a sign-in or a key of the person.
    SignIn,
    /// It cannot be on this computer.
    Never,
}

impl State {
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Missing => "missing",
            Self::SignIn => "needs a sign-in",
            Self::Never => "not for this computer",
        }
    }
}

/// What `install` would do for one of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Offer {
    /// From where, as one sentence without a full stop.
    pub(crate) what: String,
    /// The room it takes on the disk, about. `None` when nobody knows before.
    pub(crate) megabytes: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Battery {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) state: State,
    /// What it is good for, or what is missing.
    pub(crate) about: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) offer: Option<Offer>,
    /// What the person can do where Eva cannot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next: Option<String>,
}

impl Battery {
    fn detail(&self) -> String {
        match &self.next {
            Some(next) => format!("{} {next}", self.about),
            None => self.about.clone(),
        }
    }
}

/// In the order of the list. The other names are for people who type them.
const ALL: &[(&str, &str, &[&str])] = &[
    ("browser", "Browser", &[]),
    ("search", "Web search", &["web-search"]),
    ("searxng", "SearXNG", &[]),
    ("firecrawl", "Firecrawl Local", &["firecrawl-local"]),
    ("reading", "Web pages", &["web", "web-reading"]),
    ("documents", "Documents", &["pdf", "office"]),
    ("pictures", "Pictures", &["images"]),
    ("visuals", "Charts, pictures and PDFs", &["charts", "drawing", "pdf-creation"]),
    ("image-generation", "AI images", &["ai-images", "image-gen"]),
    ("video", "Video", &["videos"]),
    ("code-search", "Code search", &["code"]),
    ("memory", "Memory", &[]),
    ("skills", "Skills", &[]),
    ("mcp", "Plugins and MCP servers", &["plugins", "mcp-servers"]),
    ("sculta", "3D models (Sculta)", &["3d"]),
    #[cfg(feature = "full")]
    ("computer-use", "Computer use", &["computer", "desktop"]),
    #[cfg(feature = "full")]
    ("voice", "Voice", &["speech"]),
];

/// Opt-in small useful set: local search and page reading, documents, code search, memory, skills,
/// and MCP — without big voice, browser, computer-use, video, or 3D installs.
pub(crate) const BALANCED_IDS: &[&str] = &[
    "searxng",
    "firecrawl",
    "documents",
    "code-search",
    "memory",
    "skills",
    "mcp",
];

/// Brief explanation of the local search and reading batteries, shown before opting in.
pub(crate) const WEB_EXPLANATION: &str = "SearXNG runs in local Docker and sends searches to online engines. Automatic search tries it first, then other providers. Cargo builds Firecrawl Local to read public pages on this computer.";

/// The three optional-batteries setup choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Profile {
    Manual,
    Balanced,
    All,
}

impl Profile {
    #[cfg(feature = "full")]
    pub(crate) const ALL_CHOICES: [Self; 3] = [Self::Manual, Self::Balanced, Self::All];

    #[cfg(feature = "full")]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Balanced => "balanced",
            Self::All => "all",
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Manual => "Set it up myself",
            Self::Balanced => "Include balanced batteries",
            Self::All => "Set everything up for me",
        }
    }

    #[cfg(feature = "full")]
    pub(crate) fn summary(self) -> &'static str {
        match self {
            Self::Manual => "Install no optional batteries now (you can run `eva batteries` later).",
            Self::Balanced => "SearXNG, Firecrawl Local, documents, code search, memory, skills and plugins.",
            Self::All => "Add available tools for browsing, pictures, video, 3D, computer use and voice. You grant system permissions separately.",
        }
    }

    #[cfg(feature = "full")]
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manual" => Ok(Self::Manual),
            "balanced" => Ok(Self::Balanced),
            "all" => Ok(Self::All),
            _ => Err(format!(
                "Unknown --batteries value '{raw}'. Choose 'manual', 'balanced', or 'all'."
            )),
        }
    }

    pub(crate) fn ids(self) -> Vec<&'static str> {
        match self {
            Self::Manual => Vec::new(),
            Self::Balanced => BALANCED_IDS.to_vec(),
            Self::All => ALL.iter().map(|(id, ..)| *id).collect(),
        }
    }
}

/// What a profile install would do on this computer, before anything is changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ProfilePlan {
    pub(crate) profile: Profile,
    pub(crate) to_install: Vec<PlanInstall>,
    pub(crate) ready: Vec<&'static str>,
    pub(crate) unavailable: Vec<PlanUnavailable>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) size_summary: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct PlanInstall {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) what: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) megabytes: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct PlanUnavailable {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) state: State,
    pub(crate) reason: String,
}

impl ProfilePlan {
    pub(crate) fn from_list(profile: Profile, list: &[Battery]) -> Self {
        let ids = profile.ids();
        let mut to_install = Vec::new();
        let mut ready = Vec::new();
        let mut unavailable = Vec::new();
        let mut offers = Vec::new();
        for battery in list.iter().filter(|b| ids.contains(&b.id)) {
            if let Some(offer) = &battery.offer {
                offers.push(offer);
                to_install.push(PlanInstall {
                    id: battery.id,
                    name: battery.name,
                    what: offer.what.clone(),
                    megabytes: offer.megabytes,
                });
            } else if battery.state == State::Ready {
                ready.push(battery.name);
            } else {
                let reason = battery.detail();
                unavailable.push(PlanUnavailable {
                    id: battery.id,
                    name: battery.name,
                    state: battery.state,
                    reason,
                });
            }
        }
        let size_summary = (!offers.is_empty()).then(|| size_of(&offers));
        Self { profile, to_install, ready, unavailable, size_summary }
    }
}

/// The parts that were brought for each of them, so that no other is ever taken away.
type Brought = BTreeMap<String, Vec<String>>;

/// The computer, so that tests install nothing.
trait Computer {
    fn look(&self, id: &'static str, name: &'static str) -> Battery;
    /// Get what is missing. Each part that came is handed on at once, also when a later one fails.
    fn get(&self, id: &str, part: &mut dyn FnMut(String)) -> Result<(), String>;
    /// Use it once and say what happened, in a few words.
    fn try_once(&self, id: &str) -> Result<String, String>;
    fn take_away(&self, part: &str) -> Result<(), String>;
    /// Parts Eva brought into her own data folder outside `batteries.json` (for example speech files).
    fn extra_parts(&self, _id: &str) -> Vec<String> {
        Vec::new()
    }
    /// Run once before removing parts of `id` (for example asking the running Eva to stop a helper).
    fn before_remove(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }
    /// Run once after every part of `id` was removed cleanly.
    fn after_remove(&self, _id: &str) {}
}

/// What stands in the list, for the terminal and for the health checks.
pub(crate) fn list(data: &Path) -> Vec<Battery> {
    look_at(&here::Here::new(data))
}

fn look_at(computer: &dyn Computer) -> Vec<Battery> {
    ALL.iter().map(|(id, name, _)| computer.look(id, name)).collect()
}

fn selected(computer: &dyn Computer, ids: &[&str]) -> Vec<Battery> {
    ALL.iter().filter(|(id, ..)| ids.contains(id)).map(|(id, name, _)| computer.look(id, name)).collect()
}

fn chosen(names: &[String]) -> Result<Vec<&'static str>, String> {
    let mut ids = Vec::new();
    for name in names {
        let name = name.trim().to_ascii_lowercase();
        if name == "all" {
            return Ok(ALL.iter().map(|(id, ..)| *id).collect());
        }
        if name == "balanced" {
            for &id in BALANCED_IDS {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            continue;
        }
        let known = ALL.iter().find(|(id, _, also)| *id == name || also.contains(&name.as_str()));
        let id = known.ok_or_else(|| format!("There is no '{name}' here. Eva knows: {}, balanced, or all.", ALL.iter().map(|(id, ..)| *id).collect::<Vec<_>>().join(", ")))?.0;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The rows of the list for a person.
pub(crate) fn rows(list: &[Battery], style: &Style) -> Vec<String> {
    let width = list.iter().map(|battery| battery.name.len()).max().unwrap_or(0);
    let mut rows = Vec::new();
    for battery in list {
        let state = format!("{:<21}", battery.state.words());
        let state = match battery.state {
            State::Ready => style.green(&state),
            State::Missing | State::SignIn => style.yellow(&state),
            State::Never => style.dim(&state),
        };
        rows.push(format!("  {:<width$}  {state}  {}", battery.name, battery.about));
        if let Some(next) = &battery.next {
            rows.push(style.dim(&format!("  {:<width$}  {:<21}  {next}", "", "")));
        }
    }
    if list.iter().any(|battery| battery.offer.is_some()) {
        rows.push(String::new());
        rows.push("  Get balanced batteries: eva batteries install balanced".into());
        rows.push("  Get everything that needs no sign-in: eva batteries install all".into());
    }
    rows
}

fn size_of(offers: &[&Offer]) -> String {
    let known: u64 = offers.iter().filter_map(|offer| offer.megabytes).sum();
    let open = offers.iter().any(|offer| offer.megabytes.is_none());
    match (known, open) {
        (0, _) => "The size is not known before.".into(),
        (known, false) => format!("About {known} MB on the disk."),
        (known, true) => format!("About {known} MB on the disk, and what your package manager gets."),
    }
}

const FILE: &str = "batteries.json";

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    brought: Brought,
}

fn read(data: &Path) -> Result<Brought, String> {
    match std::fs::read_to_string(data.join(FILE)) {
        Ok(text) => serde_json::from_str::<Kept>(&text).map(|kept| kept.brought).map_err(|e| format!("Eva cannot read {}: {e}", data.join(FILE).display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Brought::new()),
        Err(e) => Err(format!("Eva cannot read {}: {e}", data.join(FILE).display())),
    }
}

fn write(data: &Path, brought: &Brought) -> Result<(), String> {
    let kept = json!(Kept { brought: brought.clone() }).to_string();
    let new = data.join(format!("{FILE}.new"));
    crate::make_folder_of_settings(data).and_then(|()| std::fs::write(&new, kept)).and_then(|()| std::fs::rename(&new, data.join(FILE))).map_err(|e| format!("Eva cannot write {}: {e}", data.join(FILE).display()))
}

/// How one of them came out, for a line and for JSON.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Outcome {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) ok: bool,
    /// It was got now.
    pub(crate) new: bool,
    /// It is still not there, and nothing here can get it.
    pub(crate) missing: bool,
    pub(crate) said: String,
}

/// Install only the offers that were shown. A real search, public page request or
/// connection to another plugin is reserved for an explicit `eva batteries try`.
fn install_rows(
    computer: &dyn Computer,
    data: &Path,
    rows: &[Battery],
    profile: bool,
    note: &mut dyn FnMut(&str),
) -> Result<Vec<Outcome>, String> {
    let mut brought = read(data)?;
    let mut outcomes = Vec::new();
    for battery in rows {
        let (id, name) = (battery.id, battery.name);
        let new = battery.offer.is_some();
        if new {
            note(&format!("{name}: getting it …"));
            let mut kept = Ok(());
            let got = computer.get(id, &mut |part| {
                let parts = brought.entry(id.into()).or_default();
                if !parts.contains(&part) {
                    parts.push(part);
                }
                // At once: a stop in the middle must not leave something that nobody can remove.
                kept = write(data, &brought);
            });
            kept?;
            if let Err(said) = got {
                outcomes.push(Outcome { id, name, ok: false, new, missing: false, said });
                continue;
            }
        } else if battery.state != State::Ready {
            let said = format!("{}. {}", battery.state.words(), battery.detail());
            outcomes.push(Outcome { id, name, ok: profile, new, missing: true, said });
            continue;
        }
        if (profile && !new) || matches!(id, "search" | "searxng" | "reading" | "mcp") {
            let said = format!("Ready. Test it with `eva batteries try {id}`.");
            outcomes.push(Outcome { id, name, ok: true, new, missing: false, said });
            continue;
        }
        note(&format!("{name}: trying it …"));
        let (ok, said) = computer.try_once(id).map_or_else(|why| (false, why), |said| (true, said));
        outcomes.push(Outcome { id, name, ok, new, missing: false, said });
    }
    Ok(outcomes)
}

/// Missing prerequisites are reported, but do not prevent the rest of a profile from installing.
fn install_profile_on(
    computer: &dyn Computer,
    data: &Path,
    plan: &ProfilePlan,
    note: &mut dyn FnMut(&str),
) -> Result<Vec<Outcome>, String> {
    if plan.profile == Profile::Manual {
        return Ok(Vec::new());
    }
    let mut rows = selected(computer, &plan.profile.ids());
    for row in &mut rows {
        // The daemon may have started since the preview. Do not fetch a newly
        // available download that the person never saw in the plan.
        if let Some(offer) = &row.offer {
            if !plan.to_install.iter().any(|item| item.id == row.id && item.what == offer.what) {
                row.offer = None;
                row.about = "The offer changed during setup. Review it with `eva batteries`.".into();
                row.next = None;
            }
        }
    }
    install_rows(computer, data, &rows, true, note)
}

/// Take away what `install` brought (and any speech files Eva downloaded) for these, the last part first.
fn remove(computer: &dyn Computer, data: &Path, ids: &[&'static str]) -> Result<Vec<Outcome>, String> {
    let mut brought = read(data)?;
    let mut outcomes = Vec::new();
    for (id, name, _) in ALL.iter().filter(|(id, ..)| ids.contains(id)) {
        let own = brought.remove(*id);
        let had_own = own.is_some();
        let mut parts = own.clone().unwrap_or_default();
        for extra in computer.extra_parts(id) {
            if !parts.contains(&extra) {
                parts.push(extra);
            }
        }
        if parts.is_empty() {
            continue;
        }
        if let Err(why) = computer.before_remove(id) {
            if let Some(own) = own {
                brought.insert((*id).into(), own);
            }
            outcomes.push(Outcome { id, name, ok: false, new: false, missing: false, said: why });
            continue;
        }
        let mut trouble = None;
        while let Some(part) = parts.pop() {
            if let Err(why) = computer.take_away(&part) {
                parts.push(part);
                trouble = Some(why);
                break;
            }
        }
        if !parts.is_empty() {
            brought.insert((*id).into(), parts);
        } else {
            computer.after_remove(id);
        }
        if had_own || !brought.is_empty() || data.join(FILE).exists() {
            write(data, &brought)?;
        }
        outcomes.push(Outcome { id, name, ok: trouble.is_none(), new: false, missing: false, said: trouble.unwrap_or_else(|| "removed".into()) });
    }
    Ok(outcomes)
}

const BY_EVA: &str = "This installs programs, so it needs a person. Open a terminal yourself and run it there.";

/// Install the profile chosen by a person in a conversation.
pub(crate) fn install_profile(plan: ProfilePlan) -> Result<Vec<Outcome>, String> {
    if crate::asking_off::started_by_eva() || crate::asking_off::an_agent_asks() {
        return Err(BY_EVA.into());
    }
    let data = crate::eva_data_dir();
    install_profile_on(&here::Here::new(&data), &data, &plan, &mut |_| ())
}

#[cfg(feature = "full")]
pub(crate) trait SetupBatteries {
    fn list(&self, data: &Path) -> Vec<Battery>;
    fn install_profile(
        &self,
        data: &Path,
        plan: &ProfilePlan,
        note: &mut dyn FnMut(&str),
    ) -> Result<Vec<Outcome>, String>;
}

#[cfg(feature = "full")]
pub(crate) struct RealSetupBatteries {
    pub(crate) plugins: std::path::PathBuf,
}

#[cfg(feature = "full")]
impl SetupBatteries for RealSetupBatteries {
    fn list(&self, runtime: &Path) -> Vec<Battery> {
        // Use the same store as `eva batteries remove`, including legacy accounts.
        look_at(&here::Here::at(&self.plugins, runtime))
    }

    fn install_profile(
        &self,
        data: &Path,
        plan: &ProfilePlan,
        note: &mut dyn FnMut(&str),
    ) -> Result<Vec<Outcome>, String> {
        install_profile_on(&here::Here::at(&self.plugins, data), &self.plugins, plan, note)
    }
}

pub(crate) fn run(action: Option<BatteriesAction>, json: bool, style: &Style) -> io::Result<ExitCode> {
    let data = crate::eva_data_dir();
    let computer = here::Here::new(&data);
    let Some(action) = action else {
        let list = look_at(&computer);
        if json {
            return print_json(&json!({ "batteries": list }));
        }
        out_line("What Eva can use on this computer")?;
        out_line("New to these tools? Run eva batteries show or eva batteries show documents.")?;
        rows(&list, style).iter().try_for_each(|row| out_line(row))?;
        return Ok(ExitCode::SUCCESS);
    };
    if crate::asking_off::started_by_eva() && matches!(action, BatteriesAction::Install { .. } | BatteriesAction::Remove { .. }) {
        return emit_error(BY_EVA, json, 1);
    }
    let shows = !json && io::stderr().is_terminal();
    let mut note = |text: &str| {
        if shows {
            let _ = writeln!(io::stderr(), "{}", style.dim(text));
        }
    };
    let ask = |question: &str| {
        let stdin = io::stdin();
        confirm_yes_no(question, "go on", stdin.is_terminal(), json, &mut stdin.lock()).map_err(|e| e.message().to_string())
    };
    let done = match action {
        BatteriesAction::Show { names } => return guide::show(&names, json, style),
        BatteriesAction::Install { names, yes } => chosen(&names).and_then(|ids| {
            let wanted = selected(&computer, &ids);
            let offers: Vec<&Offer> = wanted.iter().filter_map(|battery| battery.offer.as_ref()).collect();
            let is_all = names.iter().any(|name| name.trim().eq_ignore_ascii_case("all"));
            let is_balanced = names.iter().any(|name| name.trim().eq_ignore_ascii_case("balanced"));
            let is_profile = is_all || is_balanced;
            if !offers.is_empty() && !yes {
                let mut question = String::from("Eva gets:\n");
                for battery in &wanted {
                    if let Some(offer) = &battery.offer {
                        let size = offer.megabytes.map_or(String::new(), |mb| format!(" ({mb} MB)"));
                        question.push_str(&format!("  {}: {}{size}\n", battery.name, offer.what));
                    }
                }
                let unavailable: Vec<&Battery> = wanted
                    .iter()
                    .filter(|battery| battery.offer.is_none() && battery.state != State::Ready)
                    .collect();
                if !unavailable.is_empty() {
                    question.push_str("Needs prerequisites or sign-in (skipped for now):\n");
                    for battery in &unavailable {
                        let detail = battery.detail();
                        question.push_str(&format!("  {}: {} ({detail})\n", battery.name, battery.state.words()));
                    }
                }
                if wanted.iter().any(|b| matches!(b.id, "searxng" | "firecrawl" | "search")) {
                    question.push_str(&format!("{WEB_EXPLANATION}\n"));
                }
                if is_all {
                    question.push_str("You grant any system permissions separately.\n");
                }
                let remove_target = match names.as_slice() {
                    [_] if is_all => "all".into(),
                    [_] if is_balanced => "balanced".into(),
                    _ => ids.join(" "),
                };
                question.push_str(&format!(
                    "{} You can take it away again with: eva batteries remove {remove_target}\nGo on? [y/N] ",
                    size_of(&offers)
                ));
                if !ask(&question)? {
                    return Err("Nothing was changed.".into());
                }
            }
            install_rows(&computer, &data, &wanted, is_profile, &mut note)
        }),
        BatteriesAction::Try { names } => {
            let all = names.is_empty();
            chosen(if all { std::slice::from_ref(&ALL_WORD) } else { &names }).map(|ids| {
                let list = selected(&computer, &ids).into_iter().filter(|battery| !all || battery.state == State::Ready);
                list.map(|battery| {
                    note(&format!("{} …", battery.name));
                    let tried = if battery.state == State::Ready { computer.try_once(battery.id) } else { Err(format!("{}. {}", battery.state.words(), battery.about)) };
                    let (ok, said) = tried.map_or_else(|why| (false, why), |said| (true, said));
                    Outcome { id: battery.id, name: battery.name, ok, new: false, missing: false, said }
                })
                .collect()
            })
        }
        BatteriesAction::Remove { names, yes } => chosen(&names).and_then(|ids| {
            let brought = read(&data)?;
            let there: Vec<&str> = ALL
                .iter()
                .filter(|(id, ..)| ids.contains(id) && (brought.contains_key(*id) || !computer.extra_parts(id).is_empty()))
                .map(|(_, name, _)| *name)
                .collect();
            if there.is_empty() {
                return Err("eva batteries install brought none of these, so there is nothing to take away.".into());
            }
            if !yes && !ask(&format!("Take away what Eva got for: {}? [y/N] ", there.join(", ")))? {
                return Err("Nothing was changed.".into());
            }
            remove(&computer, &data, &ids)
        }),
    };
    match done {
        Err(why) => emit_error(&why, json, 1),
        Ok(outcomes) => {
            let well = outcomes.iter().all(|outcome| outcome.ok);
            if json {
                let _ = print_json(&json!({ "ok": well, "batteries": outcomes }))?;
            } else {
                print_outcomes(&outcomes, style)?;
            }
            Ok(if well { ExitCode::SUCCESS } else { ExitCode::from(1) })
        }
    }
}

pub(crate) fn print_outcomes(outcomes: &[Outcome], style: &Style) -> io::Result<()> {
    let width = outcomes.iter().map(|outcome| outcome.name.len()).max().unwrap_or(0);
    for outcome in outcomes {
        let mark = if outcome.ok && outcome.missing {
            style.dim(eva_tui::STOPPED)
        } else if outcome.ok {
            style.green(eva_tui::DONE)
        } else {
            style.red(eva_tui::FAILED)
        };
        let new = if outcome.new && outcome.ok { "new, " } else { "" };
        out_line(&format!("  {mark} {:<width$}  {new}{}", outcome.name, outcome.said))?;
    }
    Ok(())
}

static ALL_WORD: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| "all".into());

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A computer where these are missing. `browser` comes in two parts, and `voice` never comes.
    struct Made {
        there: RefCell<Vec<String>>,
        done: RefCell<Vec<String>>,
    }

    impl Computer for Made {
        fn look(&self, id: &'static str, name: &'static str) -> Battery {
            let there = self.there.borrow().iter().any(|part| part.starts_with(id));
            let state = match id {
                "mcp" => State::SignIn,
                "computer-use" => State::Never,
                _ if there => State::Ready,
                _ => State::Missing,
            };
            let offer = (state == State::Missing).then(|| Offer { what: format!("{id} from example.com"), megabytes: (id != "video").then_some(10) });
            Battery { id, name, state, about: String::new(), offer, next: None }
        }
        fn get(&self, id: &str, part: &mut dyn FnMut(String)) -> Result<(), String> {
            let parts: &[&str] = if id == "browser" { &["browser:one", "browser:two"] } else { &[id] };
            for name in parts {
                self.there.borrow_mut().push(name.to_string());
                part(name.to_string());
            }
            if id == "voice" { Err("No connection.".into()) } else { Ok(()) }
        }
        fn try_once(&self, id: &str) -> Result<String, String> {
            self.done.borrow_mut().push(format!("try {id}"));
            Ok("works".into())
        }
        fn take_away(&self, part: &str) -> Result<(), String> {
            self.done.borrow_mut().push(format!("remove {part}"));
            self.there.borrow_mut().retain(|there| there != part);
            if part == "documents" { Err("It is in use.".into()) } else { Ok(()) }
        }
    }

    #[test]
    fn all_is_got_tried_once_and_taken_away_again_and_nothing_else_is() {
        let data = tempfile::tempdir().unwrap();
        let computer = Made { there: RefCell::new(vec!["search".into(), "reading".into()]), done: RefCell::default() };
        let all = chosen(&["all".into()]).unwrap();
        let outcomes = install_profile_on(&computer, data.path(), &ProfilePlan::from_list(Profile::All, &look_at(&computer)), &mut |_| ()).unwrap();
        let of = |id: &str| outcomes.iter().find(|outcome| outcome.id == id);
        assert!(of("browser").unwrap().new && of("browser").unwrap().ok);
        assert!(of("search").unwrap().ok && !of("search").unwrap().new, "what is there stays unchanged");
        #[cfg(feature = "full")]
        assert_eq!((of("voice").unwrap().ok, of("voice").unwrap().said.as_str()), (false, "No connection."));
        assert!(of("mcp").unwrap().missing && of("computer-use").is_none_or(|o| o.missing));
        let tried = computer.done.borrow().iter().filter(|done| *done == "try browser").count();
        assert_eq!(tried, 1);

        computer.done.borrow_mut().clear();
        let outcomes = remove(&computer, data.path(), &all).unwrap();
        assert!(outcomes.iter().any(|outcome| outcome.id == "documents" && !outcome.ok));
        let done = computer.done.borrow().clone();
        assert_eq!(done[..2], ["remove browser:two", "remove browser:one"]);
        #[cfg(feature = "full")]
        assert!(done.contains(&"remove voice".into()), "what came of one that failed goes too");
        assert!(!done.iter().any(|done| done == "remove search" || done == "remove reading"), "{done:?}");
        assert_eq!(read(data.path()).unwrap().into_keys().collect::<Vec<_>>(), ["documents"], "it can be tried again");
    }

    #[test]
    fn the_size_and_the_names_are_plain() {
        let offer = |megabytes| Offer { what: String::new(), megabytes };
        assert_eq!(size_of(&[&offer(Some(90)), &offer(Some(20))]), "About 110 MB on the disk.");
        assert_eq!(size_of(&[&offer(Some(90)), &offer(None)]), "About 90 MB on the disk, and what your package manager gets.");
        assert_eq!(size_of(&[&offer(None)]), "The size is not known before.");
        assert_eq!(chosen(&["PDF".into(), "documents".into(), "web".into()]).unwrap(), ["documents", "reading"]);
        assert_eq!(chosen(&["3d".into(), "sculta".into()]).unwrap(), ["sculta"]);
        assert!(ALL.iter().any(|(id, name, _)| *id == "sculta" && *name == "3D models (Sculta)"));
        assert!(chosen(&["engine".into()]).unwrap_err().contains("browser, search"));
    }

    #[test]
    fn an_empty_computer_is_looked_at_without_a_change() {
        use crate::program_lookup::{ProgramLookup, SystemProgramLookup};
        use std::path::PathBuf;

        struct WithNode(SystemProgramLookup);
        impl ProgramLookup for WithNode {
            fn find_program(&self, program: &str) -> Option<PathBuf> {
                if matches!(program, "node" | "npm") {
                    Some(PathBuf::from(program))
                } else {
                    self.0.find_program(program)
                }
            }
        }

        let data = tempfile::tempdir().unwrap();
        let here = here::Here::with_lookup(data.path(), Box::new(WithNode(SystemProgramLookup::from_env())));
        let list = look_at(&here);
        assert_eq!(list.len(), ALL.len());
        let of = |id: &str| list.iter().find(|battery| battery.id == id).unwrap();
        assert_eq!((of("search").state, of("code-search").state, of("skills").state), (State::Ready, State::Ready, State::Ready));
        assert_eq!(of("browser").state, State::Missing);
        assert!(rows(&list, &Style::plain()).last().unwrap().contains("eva batteries install all"));
        assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0, "looking writes nothing");
        // The ones that need no network and no program really work.
        for id in ["code-search", "skills"] {
            here.try_once(id).unwrap();
        }
    }

    #[test]
    fn memory_battery_line_says_where_it_works() {
        let data = tempfile::tempdir().unwrap();
        let list = list(data.path());
        let mem = list.iter().find(|battery| battery.id == "memory").unwrap();
        #[cfg(feature = "full")]
        {
            assert_eq!(mem.state, State::Missing);
            assert!(mem.about.contains("runs in the background"), "{}", mem.about);
        }
        #[cfg(not(feature = "full"))]
        {
            assert_eq!(mem.state, State::Never);
            assert!(mem.about.contains("whole Eva workspace"), "{}", mem.about);
        }
    }

    #[test]
    fn a_profile_installs_only_what_the_person_saw() {
        let data = tempfile::tempdir().unwrap();
        let computer = Made { there: RefCell::new(vec!["searxng".into()]), done: RefCell::default() };
        let plan = ProfilePlan::from_list(Profile::Balanced, &look_at(&computer));
        computer.there.borrow_mut().clear();
        let outcomes = install_profile_on(&computer, data.path(), &plan, &mut |_| ()).unwrap();
        assert!(outcomes.iter().any(|o| o.id == "searxng" && !o.new && o.missing));
        assert!(outcomes.iter().any(|o| o.id == "firecrawl" && o.new));
        assert!(!read(data.path()).unwrap().contains_key("searxng"));
    }

    #[test]
    fn balanced_profile_aliases_plan_and_skips_public_test_searches() {
        assert_eq!(ALL[0].0, "browser");
        assert_eq!(ALL[1].0, "search");
        assert!(ALL.iter().any(|(id, name, _)| *id == "searxng" && *name == "SearXNG"));
        assert!(ALL.iter().any(|(id, name, aliases)| *id == "firecrawl" && *name == "Firecrawl Local" && aliases.contains(&"firecrawl-local")));
        assert_eq!(chosen(&["firecrawl-local".into()]).unwrap(), ["firecrawl"]);
        assert_eq!(
            chosen(&["balanced".into()]).unwrap(),
            ["searxng", "firecrawl", "documents", "code-search", "memory", "skills", "mcp"]
        );
        for big in ["browser", "video", "sculta", "computer-use", "voice"] {
            assert!(!BALANCED_IDS.contains(&big), "{big} must not be in balanced");
        }

        // Profile setup installs balanced set in order and does not run public test searches,
        // with only the local reader version checked.
        let data = tempfile::tempdir().unwrap();
        let computer = Made { there: RefCell::new(vec!["search".into()]), done: RefCell::default() };
        let outcomes = install_profile_on(&computer, data.path(), &ProfilePlan::from_list(Profile::Balanced, &look_at(&computer)), &mut |_| ()).unwrap();
        let done = computer.done.borrow().clone();
        assert!(!done.contains(&"try searxng".into()), "profile setup skips public test search: {done:?}");
        assert!(!done.contains(&"try search".into()), "profile setup skips public test search: {done:?}");
        assert!(done.contains(&"try firecrawl".into()), "{done:?}");
        assert!(outcomes.iter().any(|o| o.id == "searxng" && o.ok && o.new));
        assert!(outcomes.iter().any(|o| o.id == "firecrawl" && o.ok && o.new));
        assert!(outcomes.iter().any(|o| o.id == "mcp" && o.ok && o.missing));
        assert!(!outcomes.iter().any(|o| matches!(o.id, "browser" | "sculta" | "voice" | "video")));

        // `all` profile also skips public search test for both `search` and `searxng`.
        computer.done.borrow_mut().clear();
        let all_outcomes = install_profile_on(&computer, data.path(), &ProfilePlan::from_list(Profile::All, &look_at(&computer)), &mut |_| ()).unwrap();
        let done = computer.done.borrow().clone();
        assert!(!done.contains(&"try search".into()) && !done.contains(&"try searxng".into()), "{done:?}");
        assert!(all_outcomes.iter().any(|o| o.id == "search" && o.ok && !o.new));
        assert!(all_outcomes.iter().any(|o| o.id == "sculta" && o.ok && o.new));

        // Individual installs also leave public tests and other plugins alone.
        computer.done.borrow_mut().clear();
        let mut rows = selected(&computer, &["search", "searxng", "reading", "mcp"]);
        for battery in &mut rows {
            battery.state = State::Ready;
            battery.offer = None;
        }
        let single = install_rows(&computer, data.path(), &rows, false, &mut |_| ()).unwrap();
        assert!(single.iter().all(|o| o.ok));
        let done = computer.done.borrow().clone();
        assert!(done.is_empty(), "{done:?}");

        // ProfilePlan separates installs, ready items, and unavailable prerequisites.
        let list = vec![
            Battery { id: "searxng", name: "SearXNG", state: State::Missing, about: "Needs Docker.".into(), offer: None, next: Some("Install Docker.".into()) },
            Battery { id: "firecrawl", name: "Firecrawl Local", state: State::Missing, about: "Not installed.".into(), offer: Some(Offer { what: "via cargo".into(), megabytes: Some(45) }), next: None },
            Battery { id: "code-search", name: "Code search", state: State::Ready, about: "Built in.".into(), offer: None, next: None },
            Battery { id: "sculta", name: "3D models (Sculta)", state: State::Missing, about: "3D.".into(), offer: Some(Offer { what: "Sculta".into(), megabytes: Some(8) }), next: None },
        ];
        let bal_plan = ProfilePlan::from_list(Profile::Balanced, &list);
        assert_eq!(bal_plan.to_install.len(), 1);
        assert_eq!(bal_plan.to_install[0].id, "firecrawl");
        assert_eq!(bal_plan.ready, ["Code search"]);
        assert_eq!(bal_plan.unavailable.len(), 1);
        assert_eq!(bal_plan.unavailable[0].id, "searxng");
        assert!(bal_plan.unavailable[0].reason.contains("Install Docker."));

        let all_plan = ProfilePlan::from_list(Profile::All, &list);
        assert_eq!(all_plan.to_install.len(), 2);
        assert!(all_plan.to_install.iter().any(|i| i.id == "sculta"));
    }
}
