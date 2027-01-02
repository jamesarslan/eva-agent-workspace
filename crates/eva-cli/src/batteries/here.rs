//! What is on this computer, how it is got, and one real use of each.

use super::{Battery, Computer, Offer, State};
use crate::program_lookup::{ProgramLookup, SystemProgramLookup};
use eva_harness::tools::SearchFilesTool;
use eva_harness::{Tool, ToolContext, Workspace};
#[cfg(feature = "full")]
use eva_plugins::desktop;
use eva_plugins::{headless, BrowserAction, PathLookup, PluginStore, Progress, ServiceReach};
use eva_video::{Kit, Machine, ThisComputer};
use serde_json::json;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

const VIDEO: &[u8] = include_bytes!("one-second.mp4");
const PICTURE: &[u8] = include_bytes!("red.png");
/// The plugin that drives Eva's small browser. It works with every page.
pub(crate) const DRIVER: &str = "playwright";
const DRIVER_MB: u64 = 20;
#[cfg(feature = "full")]
const DESKTOP_MB: u64 = 740;
const NODE: &str = "Install Node.js (https://nodejs.org) first. Then: eva batteries install";

/// The parts that a person can have taken away again.
const SMALL: &str = "small-browser";
const ADAPTER: &str = "browser-driver";
const ACCOUNT: &str = "browser-account:";
#[cfg(feature = "full")]
const DESKTOP: &str = "desktop";
const PROGRAM: &str = "program:";
const SPEECH: &str = "speech:";

pub(super) struct Here {
    data: PathBuf,
    runtime: PathBuf,
    lookup: Box<dyn ProgramLookup>,
}

/// The programs that Eva does not carry, and their names in each package manager.
struct Package {
    program: &'static str,
    /// brew, dnf, apt-get, pacman, zypper, winget
    names: [&'static str; 6],
}

const PDF: Package = Package { program: "pdftotext", names: ["poppler", "poppler-utils", "poppler-utils", "poppler", "poppler-tools", "oschwartz10612.Poppler"] };
const FFMPEG: Package = Package { program: "ffmpeg", names: ["ffmpeg", "ffmpeg-free", "ffmpeg", "ffmpeg", "ffmpeg", "Gyan.FFmpeg"] };

const MANAGERS: [(&str, &[&str], &[&str]); 6] = [
    ("brew", &["install"], &["uninstall"]),
    ("dnf", &["install", "-y"], &["remove"]),
    ("apt-get", &["install", "-y"], &["remove"]),
    ("pacman", &["-S", "--noconfirm"], &["-R"]),
    ("zypper", &["install", "-y"], &["remove"]),
    ("winget", &["install", "--exact", "--id"], &["uninstall", "--exact", "--id"]),
];

impl Package {
    /// The line that installs or removes it here, or `None` without a package manager that Eva knows.
    fn line(&self, remove: bool, has: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
        let (at, (manager, install, away)) = MANAGERS.iter().enumerate().find(|(_, (manager, ..))| has(manager))?;
        // Homebrew and winget install for the person. The others belong to the whole computer.
        let as_root = !matches!(*manager, "brew" | "winget");
        let words = as_root.then_some("sudo").into_iter().chain([*manager]).chain(if remove { *away } else { *install }.iter().copied()).chain([self.names[at]]);
        Some(words.map(str::to_string).collect())
    }

    fn offer(&self, lookup: &dyn ProgramLookup) -> Option<Offer> {
        self.line(false, &|name| lookup.find_program(name).is_some()).map(|line| Offer { what: format!("{}, with: {}", self.program, line.join(" ")), megabytes: None })
    }

    fn change(&self, remove: bool, lookup: &dyn ProgramLookup) -> Result<(), String> {
        let line = self.line(remove, &|name| lookup.find_program(name).is_some()).ok_or_else(|| format!("Eva knows no package manager here. Install {} yourself.", self.program))?;
        // Keep package manager output out of setup's JSON document.
        let ended = Command::new(&line[0]).args(&line[1..]).stdout(std::io::stderr()).status().map_err(|e| format!("{} did not start: {e}", line[0]))?;
        if !ended.success() {
            return Err(format!("This did not work: {}", line.join(" ")));
        }
        if !remove && ThisComputer::default().program(self.program).is_none() {
            return Err(format!("{} is installed. A new terminal will find it.", self.program));
        }
        Ok(())
    }
}

fn small_browser(data: &Path) -> bool {
    headless::program(data).is_some()
}

// A battery check has neither a project nor a chat to authorize a scoped account.
fn available(account: &eva_plugins::AccountView) -> bool {
    account.enabled.eva != Some(false) && account.enabled.open_to_all() && account.enabled.projects.is_empty()
}

fn program(account: &eva_plugins::AccountView, catalog: &eva_plugins::Catalog) -> bool {
    available(account) && account.service != DRIVER && account.service != eva_plugins::my_chrome::SERVICE
        && account.entry(catalog).is_some_and(|entry| !matches!(entry.reach(account.read_only), ServiceReach::NotAToolServer))
}

impl Here {
    pub(super) fn new(data: &Path) -> Self {
        Self::at(data, &crate::base::resolve_eva_home())
    }

    pub(super) fn at(data: &Path, runtime: &Path) -> Self {
        Self { data: data.to_path_buf(), runtime: runtime.to_path_buf(), lookup: Box::new(SystemProgramLookup::from_env()) }
    }

    #[cfg(test)]
    pub(super) fn with_lookup(data: &Path, lookup: Box<dyn ProgramLookup>) -> Self {
        Self { lookup, ..Self::at(data, data) }
    }

    fn store(&self) -> Result<PluginStore<eva_plugins::ChainedVault>, String> {
        PluginStore::open_default(&self.data).map_err(|e| e.to_string())
    }

    /// The account through which Eva drives a browser, when it is ready and on for her.
    fn driver(&self) -> Option<String> {
        let store = self.store().ok()?;
        let entry = store.catalog().get(DRIVER)?;
        if !store.adapter_state(entry).installed() {
            return None;
        }
        store.list_accounts(None).ok()?.into_iter().find(|account| {
            account.service == DRIVER && available(account) && account.ready && account.managed_browser
        }).map(|account| account.id)
    }

    fn folder(&self) -> Result<tempfile::TempDir, String> {
        tempfile::tempdir().map_err(|e| format!("Eva cannot write a file to try: {e}"))
    }

    fn browser(&self) -> (State, String, Option<Offer>, Option<String>) {
        let now = headless::setup(&self.data);
        if !now.supported {
            return (State::Never, "Eva has no small browser for this kind of computer.".into(), None, Some("eva plugins add playwright uses the Chrome that is here.".into()));
        }
        if now.installed && self.driver().is_some() {
            return (State::Ready, "Any page and your own app, in Eva's own browser without a window.".into(), None, None);
        }
        let about = "Eva cannot open a page in a browser yet.".to_string();
        if self.lookup.find_program("node").is_none() || self.lookup.find_program("npm").is_none() {
            return (State::Missing, about, None, Some(format!("{NODE} browser")));
        }
        let megabytes = if now.installed { DRIVER_MB } else { 2 * now.megabytes + DRIVER_MB };
        (State::Missing, about, Some(Offer { what: "Chrome without a window from Google, and Playwright from npmjs.org".into(), megabytes: Some(megabytes) }), None)
    }

    fn get_browser(&self, part: &mut dyn FnMut(String)) -> Result<(), String> {
        let store = self.store()?;
        let accounts = store.list_accounts(None).map_err(|e| e.to_string())?;
        let mut drivers = accounts.into_iter().filter(|account| account.service == DRIVER).peekable();
        let existing = if drivers.peek().is_some() {
            Some(drivers.find(available).ok_or("Playwright is off or limited to certain agents or projects. Review it in Tools before installing the browser.")?)
        } else {
            None
        };
        if !small_browser(&self.data) {
            headless::install(&self.data, &Progress::default()).map_err(|e| e.to_string())?;
            part(SMALL.into());
        }
        let entry = store.catalog().get(DRIVER).ok_or("This Eva does not know Playwright.")?;
        if !store.adapter_state(entry).installed() {
            store.install_adapter(DRIVER).map_err(|e| e.to_string())?;
            part(ADAPTER.into());
        }
        let account = match existing {
            Some(account) => account,
            None => {
                let none = Default::default();
                let account = store.save_account(DRIVER, "Browser", &none, &none, None, &[]).map_err(|e| e.to_string())?;
                part(format!("{ACCOUNT}{}", account.id));
                account
            }
        };
        if !account.managed_browser {
            store.choose_browser(&account.id, DRIVER, false, BrowserAction::Use).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn try_browser(&self) -> Result<String, String> {
        const WORDS: &str = "The browser of Eva works";
        let account = self.driver().ok_or("It is not set up.")?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        // It ends with this program. A browser may ask more than once.
        std::thread::spawn(move || {
            for mut asked in listener.incoming().flatten() {
                let _ = asked.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = asked.read(&mut [0; 4096]);
                // The words come from a script, so a program that only reads the file does not find them.
                let page = format!("<!doctype html><title>Eva</title><h1></h1><script>document.querySelector('h1').textContent = ['{}'].join(' ')</script>", WORDS.replace(' ', "','"));
                let _ = write!(asked, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
            }
        });
        let mut config = self.store()?.attended_mcp_config(&account, &PathLookup).map_err(|e| e.to_string())?;
        // Otherwise it leaves what it saw in the folder where the person is.
        let leaves = self.folder()?;
        if let eva_mcp::TransportConfig::Stdio { env, .. } = &mut config.transport {
            env.insert("PLAYWRIGHT_MCP_OUTPUT_DIR".into(), leaves.path().to_string_lossy().into_owned());
        }
        let client = eva_mcp::McpClient::connect(&config).map_err(|e| e.about("The browser"))?;
        let said = client.call_tool("browser_navigate", json!({ "url": format!("http://{address}/") }), Some(Duration::from_secs(60)), None);
        // The page is described in the answer, or in the next one.
        let mut seen = said.map(|said| eva_mcp::render_content_blocks(&said.content)).map_err(|e| e.about("The browser"));
        if seen.as_ref().is_ok_and(|seen| !seen.contains(WORDS)) {
            seen = client.call_tool("browser_snapshot", json!({}), Some(Duration::from_secs(30)), None).map(|said| eva_mcp::render_content_blocks(&said.content)).map_err(|e| e.about("The browser"));
        }
        let _ = client.shutdown();
        if seen?.contains(WORDS) { Ok("opened a page and read it".into()) } else { Err("The browser opened a page and showed nothing of it.".into()) }
    }

    fn programs(&self) -> (State, String, Option<Offer>, Option<String>) {
        let ready = |about: String| (State::Ready, about, None, None);
        let store = match self.store() {
            Ok(store) => store,
            Err(why) => return (State::Missing, why, None, None),
        };
        let accounts = match store.list_accounts(None) {
            Ok(accounts) => accounts,
            Err(why) => return (State::Missing, why.to_string(), None, None),
        };
        let (good, bad): (Vec<_>, Vec<_>) = accounts.iter().filter(|account| program(account, store.catalog())).partition(|account| account.ready);
        match (good.len(), bad.first()) {
            (0, None) => ready("No plugin servers are available to Eva outside a chat or project. Manage: eva plugins list, eva mcp add.".into()),
            (some, Some(first)) => {
                let about = format!("{some} ready. {} needs a sign-in or a key{}.", first.label, if bad.len() > 1 { format!(", and {} more", bad.len() - 1) } else { String::new() });
                (State::SignIn, about, None, Some(format!("eva plugins test {}", first.name)))
            }
            (some, None) => ready(format!("{some} connected: {}. Manage: eva plugins list, eva mcp add, eva mcp remove.", good.iter().map(|account| account.label.as_str()).collect::<Vec<_>>().join(", "))),
        }
    }

    fn try_programs(&self) -> Result<String, String> {
        let store = self.store()?;
        let (mut tools, mut servers) = (0, 0);
        for account in store.list_accounts(None).map_err(|e| e.to_string())? {
            if !account.ready || !program(&account, store.catalog()) {
                continue;
            }
            tools += crate::plugins_cmd::fetch_account_tools(&store, &account, &PathLookup)?.len();
            servers += 1;
        }
        if servers == 0 {
            return Err("No ready plugin servers are available to test outside a chat or project. Check eva plugins list.".into());
        }
        Ok(format!("{servers} answered, with {tools} tools"))
    }

    #[cfg(feature = "full")]
    fn desktop(&self) -> (State, String, Option<Offer>, Option<String>) {
        if !desktop::SUPPORTED {
            return (State::Never, "Eva works with other programs on a Mac and on Windows only.".into(), None, None);
        }
        let now = desktop::setup(&self.data);
        if now.installed {
            return (State::Ready, "Eva clicks and types in your programs, in the chat of her window. The computer asks you for the permission.".into(), None, None);
        }
        let about = "Eva cannot use your other programs yet.".to_string();
        if !(now.node && now.npm) {
            return (State::Missing, about, None, Some(format!("{NODE} computer-use")));
        }
        (State::Missing, about, Some(Offer { what: "DSH Computer Use from npmjs.org".into(), megabytes: Some(DESKTOP_MB) }), None)
    }

    #[cfg(feature = "full")]
    fn voice(&self) -> (State, String, Option<Offer>, Option<String>) {
        let now = match crate::voice_cmd::now(&self.data) {
            Ok(now) => now,
            Err(why) => return (State::Missing, "Speaking goes through the running Eva.".into(), None, Some(why)),
        };
        match now.setup {
            _ if now.ready => (State::Ready, format!("Eva writes down what you say, on {}.", now.computer), None, None),
            Some(setup) => {
                let brew = if cfg!(target_os = "macos") { ", and brew install whisper-cpp" } else { "" };
                let offer = Offer { what: format!("whisper.cpp and its model from github.com and huggingface.co{brew}"), megabytes: Some((setup.bytes - setup.done).div_ceil(1_000_000)) };
                (State::Missing, "Eva cannot write down what you say yet.".into(), Some(offer), None)
            }
            None => (State::Missing, "Eva cannot write down what you say on this computer.".into(), None, Some("eva voice says what helps.".into())),
        }
    }

    fn speech_files(&self) -> Vec<String> {
        let files = std::fs::read_dir(self.data.join("speech")).into_iter().flatten().flatten();
        files
            .filter_map(|file| file.file_name().into_string().ok())
            .filter(|name| {
                name == "engine"
                    || name == "new"
                    || (name.starts_with("ggml-") && name.ends_with(".bin"))
                    || (name.starts_with("cohere-transcribe-") && name.ends_with(".gguf"))
                    || name.starts_with("transcribe-native-")
            })
            .collect()
    }

    fn try_documents(&self) -> Result<String, String> {
        const WORDS: &str = "Eva reads this page";
        let folder = self.folder()?;
        let file = folder.path().join("page.pdf");
        std::fs::write(&file, a_pdf(WORDS)).map_err(|e| e.to_string())?;
        let shown = eva_files::read(&file, "page.pdf", Arc::new(ThisComputer { limit: Duration::from_secs(30) }), &AtomicBool::new(false))?;
        shown.filter(|shown| shown.text.contains(WORDS)).map(|_| "read the text of a PDF".to_string()).ok_or_else(|| "The text of a PDF could not be read.".into())
    }

    fn try_picture(&self) -> Result<String, String> {
        let folder = self.folder()?;
        let file = folder.path().join("red.png");
        std::fs::write(&file, PICTURE).map_err(|e| e.to_string())?;
        let copy = eva_files::copy_within(&file, (100_000, 16), &ThisComputer { limit: Duration::from_secs(30) }, &AtomicBool::new(false));
        let size = copy.and_then(|copy| eva_files::picture_size(&copy));
        size.filter(|(width, height)| *width.max(height) <= 16).map(|_| "made a smaller copy of a picture".to_string()).ok_or_else(|| "A picture could not be made smaller.".into())
    }

    fn try_video(&self) -> Result<String, String> {
        let folder = self.folder()?;
        let file = folder.path().join("one-second.mp4");
        std::fs::write(&file, VIDEO).map_err(|e| e.to_string())?;
        let kit = Kit::find(Arc::new(ThisComputer { limit: Duration::from_secs(60) })).ok_or("There is no program for videos.")?;
        let stop = AtomicBool::new(false);
        let picture = kit.picture(&file, 0.4, 64, folder.path(), &stop).map_err(|e| e.to_string())?;
        eva_files::picture_size(&picture).map(|_| "took a picture out of a video".to_string()).ok_or_else(|| "No picture came out of the video.".into())
    }

    fn try_code_search(&self) -> Result<String, String> {
        let folder = self.folder()?;
        std::fs::write(folder.path().join("a.rs"), "fn first() {}\nfn wanted() {}\n").map_err(|e| e.to_string())?;
        let workspace = Workspace::new(folder.path()).map_err(|e| e.to_string())?;
        let stop = AtomicBool::new(false);
        let found = SearchFilesTool.run(json!({ "query": "wanted" }), &ToolContext::new(&workspace, &stop));
        if !found.is_error && found.content.contains("a.rs") { Ok("found a line in a file".into()) } else { Err(found.content) }
    }

    fn try_skills(&self) -> Result<String, String> {
        let mut read = 0;
        for kit in eva_kits::list_kits() {
            for skill in eva_kits::list_skills(&kit.id).map_err(|e| e.to_string())? {
                eva_kits::load_skill(&kit.id, &skill.name).map_err(|e| e.to_string())?;
                read += 1;
            }
        }
        Ok(format!("read {read} skills"))
    }

    fn web(&self) -> Result<eva_webtools::WebConfig, String> {
        let path = self.data.join(crate::settings_cmd::SETTINGS_FILE_NAME);
        crate::settings_cmd::load_settings_from_path(&path, &Default::default())
            .map(|settings| crate::web_search_cmd::web_config_in(&settings, &self.runtime))
    }
}

/// One page with these words. The places of its parts are counted, as a reader wants them.
fn a_pdf(words: &str) -> String {
    let text = format!("BT /F1 12 Tf 20 100 Td ({words}) Tj ET");
    let parts = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>".to_string(),
        format!("<</Length {}>>stream\n{text}\nendstream", text.len()),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
    ];
    let mut file = String::from("%PDF-1.4\n");
    let mut places = String::new();
    for (at, part) in parts.iter().enumerate() {
        places.push_str(&format!("{:010} 00000 n \n", file.len()));
        file.push_str(&format!("{} 0 obj{part}endobj\n", at + 1));
    }
    let start = file.len();
    file + &format!("xref\n0 6\n0000000000 65535 f \n{places}trailer<</Size 6/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n")
}

impl Computer for Here {
    fn look(&self, id: &'static str, name: &'static str) -> Battery {
        let machine = ThisComputer::default();
        let ready = |about: &str| (State::Ready, about.to_string(), None, None);
        let by_package = |there: bool, good: &str, bad: &str, package: &Package| {
            if there {
                return ready(good);
            }
            let offer = package.offer(&*self.lookup);
            let next = offer.is_none().then(|| format!("Install {} with the package manager of this computer.", package.program));
            (State::Missing, bad.to_string(), offer, next)
        };
        let (state, about, offer, next) = match id {
            "firecrawl" => return super::firecrawl::look(&self.data, &self.runtime),
            "searxng" => return super::searxng::look(&self.data, &self.runtime, &*self.lookup),
            "browser" => self.browser(),
            "search" => match self.web().map(|web| eva_webtools::SearchChain::from_config(&web)) {
                Err(why) => (State::Missing, why, None, None),
                Ok(Some(chain)) => {
                    let order = chain.sources().into_iter().map(|id| id.title()).collect::<Vec<_>>().join(", ");
                    ready(&format!("In order: {order}."))
                }
                Ok(None) => (State::Missing, eva_webtools::SEARCH_OFF.into(), None, None),
            },
            "reading" => ready("Any public page as text."),
            "visuals" => ready("Make charts, tables, drawings and PDFs locally. Built in, also available through eva mcp visuals."),
            "image-generation" if eva_images::enabled(&self.data, eva_images::Audience::Native) => ready("AI images are configured. Each generation uses the selected provider's quota or billing."),
            "image-generation" => (State::SignIn, "AI images are off or unavailable.".into(), None, Some("Choose an image provider in Models.".into())),
            "documents" => by_package(machine.program("pdftotext").is_some(), "PDF, Word, Excel, PowerPoint, OpenDocument and notebooks.", "Office files and notebooks can be read. The text of a PDF needs pdftotext.", &PDF),
            "pictures" => by_package(["sips", "magick", "ffmpeg"].iter().any(|name| machine.program(name).is_some()), "Models that see get your pictures, made smaller where they are too large.", "Pictures work, but Eva cannot make a large one smaller.", &FFMPEG),
            "video" => by_package(Kit::find(Arc::new(machine)).is_some(), "Eva watches a video in pictures, and cuts it.", "A video can only be sent as it is.", &FFMPEG),
            "code-search" => ready("Every file of the project, built in."),
            #[cfg(feature = "full")]
            "memory" => match crate::memory_tools::connect(&self.data) {
                Ok(_) => ready("What Eva remembers across chats and runs. /memory shows or changes it."),
                Err(why) => (State::Missing, "Works across chats and runs while Eva runs in the background.".into(), None, Some(why.user_message())),
            },
            #[cfg(not(feature = "full"))]
            "memory" => (State::Never, "Not in the terminal agent alone. Only in the whole Eva workspace.".into(), None, None),
            "skills" => {
                let count = eva_kits::list_kits()
                    .into_iter()
                    .flat_map(|kit| kit.skills)
                    .map(|skill| skill.name)
                    .collect::<std::collections::BTreeSet<_>>()
                    .len();
                ready(&format!("From your project (.eva/skills, .agents/skills or .claude/skills), plus {count} in Eva's starter kits when one fits."))
            }
            "mcp" => self.programs(),
            "sculta" => super::sculta::look(&self.data),
            #[cfg(feature = "full")]
            "computer-use" => self.desktop(),
            #[cfg(feature = "full")]
            _ => self.voice(),
            #[cfg(not(feature = "full"))]
            _ => (State::Never, String::new(), None, None),
        };
        Battery { id, name, state, about, offer, next }
    }

    fn get(&self, id: &str, part: &mut dyn FnMut(String)) -> Result<(), String> {
        let package = |package: &Package, part: &mut dyn FnMut(String)| {
            package.change(false, &*self.lookup)?;
            part(format!("{PROGRAM}{}", package.program));
            Ok(())
        };
        match id {
            "firecrawl" => super::firecrawl::install(&self.data, &self.runtime, part),
            "searxng" => super::searxng::install(&self.data, &self.runtime, &*self.lookup, part),
            "browser" => self.get_browser(part),
            "documents" => package(&PDF, part),
            "pictures" | "video" if ThisComputer::default().program("ffmpeg").is_some() => Ok(()),
            "pictures" | "video" => package(&FFMPEG, part),
            "sculta" => {
                let recorded = super::sculta::install(&self.data)?;
                part(recorded);
                Ok(())
            }
            #[cfg(feature = "full")]
            "computer-use" => {
                desktop::install(&self.data, false, &Progress::default()).map_err(|e| e.to_string())?;
                part(DESKTOP.into());
                Ok(())
            }
            #[cfg(feature = "full")]
            "voice" => {
                let before = self.speech_files();
                crate::voice_cmd::get(&self.data)?;
                self.speech_files().into_iter().filter(|name| !before.contains(name)).for_each(|name| part(format!("{SPEECH}{name}")));
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn try_once(&self, id: &str) -> Result<String, String> {
        match id {
            "firecrawl" => super::firecrawl::check(&self.data, &self.runtime),
            "searxng" => super::searxng::check(&self.data, &self.runtime),
            "browser" => self.try_browser(),
            "search" => {
                let chain = eva_webtools::SearchChain::from_config(&self.web()?).ok_or("It is switched off.")?;
                let answer = chain.search("Rust programming language", 3, false, &|| false).map_err(|e| e.to_string())?;
                let source = answer.source.filter(|_| !answer.results.is_empty()).ok_or("The search found nothing. The services may be busy. Try again in some minutes.")?;
                Ok(format!("found {} pages with {}", answer.results.len(), source.title()))
            }
            "reading" => {
                let reader = eva_webtools::fresh_reader(&self.web()?);
                // Two of them, because one site can be away.
                let tries = [("https://example.com/", "Example"), ("https://www.rust-lang.org/", "Rust")].map(|(url, word)| match reader.read_page(url) {
                    Ok(page) if page.markdown.contains(word) => Ok(format!("read {}", page.final_url)),
                    Ok(_) => Err(format!("{url} came back empty.")),
                    Err(e) => Err(e.to_string()),
                });
                tries.into_iter().reduce(|one, other| one.or(other)).unwrap_or_else(|| Err("Nothing was read.".into()))
            }
            "documents" => self.try_documents(),
            "visuals" => {
                let chart = eva_visuals::render(&json!({"kind":"chart","title":"Hours","labels":["Mon","Tue"],"values":[1,2]}))?;
                let pdf = eva_visuals::render(&json!({"kind":"pdf","title":"Hours","text":"Three hours."}))?;
                if chart.bytes.starts_with(b"\x89PNG") && pdf.bytes.starts_with(b"%PDF-") {
                    Ok("made a PNG chart and a PDF locally".into())
                } else {
                    Err("Eva could not verify the chart and PDF.".into())
                }
            }
            "image-generation" => Ok("Image settings are enabled. This check creates no image and does not check the account quota.".into()),
            "pictures" => self.try_picture(),
            "video" => self.try_video(),
            "code-search" => self.try_code_search(),
            #[cfg(feature = "full")]
            "memory" => {
                let api = crate::memory_tools::connect(&self.data).map_err(|e| e.user_message())?;
                let (status, _) = api.request_value("GET", "/api/memory/search?q=eva", None).map_err(|e| e.user_message())?;
                if status == 200 { Ok("looked something up".into()) } else { Err(format!("Eva answered with the error {status}.")) }
            }
            #[cfg(not(feature = "full"))]
            "memory" => Err("Memory needs the whole Eva workspace.".into()),
            "skills" => self.try_skills(),
            "mcp" => self.try_programs(),
            "sculta" => crate::sculta_cmd::try_once(&self.data),
            #[cfg(feature = "full")]
            "computer-use" => desktop::program(&self.data).map(|_| "is whole. It is not used here, because that would move your mouse".to_string()).ok_or_else(|| "It is not whole. Install it again.".into()),
            #[cfg(feature = "full")]
            _ => crate::voice_cmd::try_once(&self.data).map(|ms| format!("the engine answered after {:.1} s", ms as f64 / 1000.0)),
            #[cfg(not(feature = "full"))]
            _ => Err("Eva does not know this one.".into()),
        }
    }

    fn take_away(&self, part: &str) -> Result<(), String> {
        let said = |e: eva_plugins::Error| e.to_string();
        if part.starts_with("firecrawl-") {
            return super::firecrawl::remove(&self.data, part);
        }
        if part.starts_with("searxng:") {
            return super::searxng::remove(&self.runtime, &*self.lookup, part);
        }
        if part.starts_with(super::sculta::PART_PREFIX) {
            return super::sculta::remove_part(&self.data, part);
        }
        if let Some(id) = part.strip_prefix(ACCOUNT) {
            let store = self.store()?;
            let there = store.list_accounts(None).map_err(said)?.iter().any(|account| account.id == id);
            return if there { store.delete_account(id).map(drop).map_err(said) } else { Ok(()) };
        }
        if let Some(program) = part.strip_prefix(PROGRAM) {
            let package = [&PDF, &FFMPEG].into_iter().find(|package| package.program == program).ok_or("Eva does not know this program.")?;
            return if ThisComputer::default().program(program).is_some() { package.change(true, &*self.lookup) } else { Ok(()) };
        }
        if let Some(name) = part.strip_prefix(SPEECH).filter(|name| self.speech_files().iter().any(|there| there == name)) {
            let place = self.data.join("speech").join(name);
            let gone = if place.is_dir() { std::fs::remove_dir_all(&place) } else { std::fs::remove_file(&place) };
            #[cfg(feature = "full")]
            let how = "run `eva service stop` first";
            #[cfg(not(feature = "full"))]
            let how = "end her other conversations first";
            return gone.map_err(|e| format!("{} could not be removed: {e}. If Eva is running and holds it, {how}.", place.display()));
        }
        match part {
            SMALL if small_browser(&self.data) => headless::remove(&self.data).map_err(said),
            ADAPTER => {
                let store = self.store()?;
                let there = store.catalog().get(DRIVER).is_some_and(|entry| store.adapter_state(entry).installed());
                if there { store.remove_adapter(DRIVER).map_err(said) } else { Ok(()) }
            }
            #[cfg(feature = "full")]
            DESKTOP if desktop::setup(&self.data).installed => desktop::remove(&self.data).map_err(said),
            _ => Ok(()),
        }
    }

    fn extra_parts(&self, id: &str) -> Vec<String> {
        #[cfg(feature = "full")]
        if id == "voice" {
            return self.speech_files().into_iter().map(|name| format!("{SPEECH}{name}")).collect();
        }
        let _ = id;
        Vec::new()
    }

    fn before_remove(&self, id: &str) -> Result<(), String> {
        #[cfg(feature = "full")]
        if id == "voice" {
            crate::voice_cmd::stop(&self.data)?;
        }
        let _ = id;
        Ok(())
    }

    fn after_remove(&self, id: &str) {
        #[cfg(feature = "full")]
        if id == "voice" {
            let _ = std::fs::remove_dir(self.data.join("speech"));
        }
        let _ = id;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_checks_leave_paused_private_and_other_engine_accounts_alone() {
        let data = tempfile::tempdir().unwrap();
        let here = Here::new(data.path());
        let store = PluginStore::with_default_catalog(data.path(), eva_plugins::MemoryVault::new()).unwrap();
        let account = store.save_unassigned_account("context7", "Demo docs", &Default::default(), &Default::default()).unwrap();
        let listed = || here.programs().1.contains("Demo docs");
        let skipped = || {
            assert!(!listed());
            assert!(here.try_programs().unwrap_err().starts_with("No ready plugin servers"));
        };
        store.set_account_engines(&account.id, false, &[eva_plugins::Harness::Codex].into()).unwrap();
        skipped();
        store.set_account_engines(&account.id, true, &Default::default()).unwrap();
        assert!(listed());
        store.set_paused(&account.id, true).unwrap();
        skipped();
        store.set_paused(&account.id, false).unwrap();
        store.set_only_for(&account.id, Some(eva_plugins::OnlyFor::Agents(vec!["eva".into()]))).unwrap();
        skipped();
        let driver = store.save_account(DRIVER, "Browser", &Default::default(), &Default::default(), None, &[]).unwrap();
        store.set_paused(&driver.id, true).unwrap();
        assert!(here.get_browser(&mut |_| panic!("unexpected install")).unwrap_err().contains("Playwright is off"));
    }

    #[test]
    fn each_package_manager_gets_a_line_a_person_would_type() {
        let line = |manager: &str, package: &Package, remove| package.line(remove, &|name| name == manager).map(|line| line.join(" "));
        assert_eq!(line("brew", &PDF, false).unwrap(), "brew install poppler");
        assert_eq!(line("dnf", &FFMPEG, false).unwrap(), "sudo dnf install -y ffmpeg-free");
        assert_eq!(line("apt-get", &PDF, true).unwrap(), "sudo apt-get remove poppler-utils", "it asks before it takes others with it");
        assert_eq!(line("winget", &FFMPEG, false).unwrap(), "winget install --exact --id Gyan.FFmpeg");
        assert_eq!(line("other", &PDF, false), None);
    }

    #[test]
    fn a_part_that_is_gone_already_is_no_trouble() {
        let data = tempfile::tempdir().unwrap();
        let here = Here::new(data.path());
        for part in [SMALL, ADAPTER, "desktop", "browser-account:0123456789abcdef", "speech:../eva.toml", "speech:ggml-x.bin"] {
            here.take_away(part).unwrap();
        }
        std::fs::create_dir_all(data.path().join("speech/engine")).unwrap();
        std::fs::write(data.path().join("eva.toml"), "").unwrap();
        here.take_away("speech:../eva.toml").unwrap();
        here.take_away("speech:engine").unwrap();
        assert!(here.take_away("sculta:../eva.toml").is_err());
        assert!(data.path().join("eva.toml").is_file() && !data.path().join("speech/engine").exists());
    }
}
