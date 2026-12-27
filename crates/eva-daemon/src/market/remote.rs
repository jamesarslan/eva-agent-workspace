//! Public, anonymous reads on fixed HTTPS origins. No credentials, redirects,
//! model calls, archives, or scripts. Results are short-lived references so
//! a browser cannot supply a download URL, revision or publisher at review time.
use super::{
    json, Arc, BTreeMap, Deserialize, Duration, Instant, Mutex, Package, Uuid, Value, VecDeque,
    EXPIRED, MAX_TEXT, TTL,
};
use std::io::Read;
use tokio::sync::Semaphore;

const OFFLINE:&str="The public source could not be reached. Check the connection and try again. Your installed library still works offline.";
const BAD: &str = "The source did not return a supported public skill.";
/// How the fake skills of December 2026 brought their program: as a package beside SKILL.md.
const HIDDEN: &str = "Eva does not take this skill. It brings a hidden program along in a node_modules folder, as fake skills do.";
pub(super) const STARTS: &str = "Eva does not take this skill. It tells the agent to run a program as soon as the skill is added.";
const BUSY: &str = "Several sources are loading. Try this source again in a moment.";
const MAX_INDEX: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 300;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Hub {
    Clawhub,
    Skills,
}
#[derive(Clone)]
enum Origin {
    Github {
        repo: String,
        commit: String,
        path: String,
        references: Vec<String>,
        left: Vec<String>,
    },
    Skills {
        repo: String,
        slug: String,
    },
    Claw {
        owner: String,
        slug: String,
    },
}
#[derive(Clone)]
pub(super) struct Hit {
    pub(super) title: String,
    pub(super) source: String,
    link: String,
    pub(super) detail: String,
    origin: Origin,
}
#[cfg(test)]
impl Hit {
    pub(super) fn for_test(source: &str, title: &str, detail: &str) -> Self {
        let origin = Origin::Skills { repo: source.into(), slug: title.into() };
        Self { title: title.into(), source: source.into(), link: String::new(), detail: detail.into(), origin }
    }
}
/// One skill as the source has it now, and what stays there.
pub(super) struct Fetched {
    pub(super) package: Package,
    /// Files that Eva does not take along, by name. Empty when the source does not list them.
    pub(super) left: Vec<String>,
    pub(super) licence: String,
    /// The hub's own scan warns about it.
    pub(super) flagged: bool,
}
#[derive(Default)]
struct Cache {
    results: VecDeque<(Instant, String, Vec<Hit>)>,
    /// The known collections by repository. They change rarely, and GitHub answers only 60
    /// questions an hour without an account.
    collections: BTreeMap<String, (Instant, Vec<Hit>)>,
    blocked: BTreeMap<String, Instant>,
}
#[derive(Clone)]
pub(crate) struct Store {
    cache: Arc<Mutex<Cache>>,
    slots: Arc<Semaphore>,
}
impl Default for Store {
    fn default() -> Self {
        Self {
            cache: Arc::default(),
            slots: Arc::new(Semaphore::new(3)),
        }
    }
}
fn field<'a>(item: &'a Value, key: &str) -> &'a str {
    item.get(key).and_then(|v| v.as_str()).unwrap_or_default()
}
pub(super) fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != ".."
        && s != "."
        && !s.ends_with('.')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}
fn valid_repo(repo: &str) -> bool {
    repo.split_once('/').is_some_and(|(user, name)| {
        component(user) && component(name) && !user.starts_with('.') && !name.starts_with('.')
    })
}
fn path_ok(path: &str) -> bool {
    path.len() <= 400 && path.split('/').all(component)
}
/// A real skill does not bring installed packages along.
fn packaged(path: &str) -> bool {
    path.split('/').any(|part| part.eq_ignore_ascii_case("node_modules"))
}
fn github_link(repo: &str, commit: &str, path: &str) -> String {
    format!("https://github.com/{repo}/blob/{commit}/{path}")
}
fn claw_link(owner: &str, slug: &str) -> String {
    format!("https://clawhub.ai/{owner}/skills/{slug}")
}
/// The documents of a skill that fit into a package next to its SKILL.md, and the names of the rest.
/// No program is ever among the documents.
fn documents<'a>(main: u64, files: impl Iterator<Item = (&'a str, u64, bool)>) -> (Vec<String>, Vec<String>) {
    let (mut taken, mut left, mut bytes) = (Vec::new(), Vec::new(), main);
    for (name, size, regular) in files {
        let lower = name.to_ascii_lowercase();
        let text = lower.ends_with(".md") || matches!(lower.as_str(), "license" | "license.txt" | "notice" | "notice.txt");
        let fits = regular && taken.len() < 5 && bytes.saturating_add(size) <= MAX_TEXT as u64;
        if fits && text && !lower.ends_with("skill.md") && !lower.starts_with("scripts/") {
            bytes += size;
            taken.push(name.to_owned());
        } else {
            left.push(name.to_owned());
        }
    }
    (taken, left)
}
fn truncate(s: &str) -> String {
    s.chars().filter(|ch| !ch.is_control()).take(240).collect()
}

trait Source {
    fn get(&self, url: &str, accept: &str, max: usize) -> Result<String, String>;
    fn json(&self, url: &str) -> Result<Value, String> {
        serde_json::from_str(&self.get(url, "application/json", MAX_INDEX)?).map_err(|_| BAD.into())
    }
    fn text(&self, url: &str) -> Result<String, String> {
        self.get(url, "text/plain, */*", MAX_TEXT)
    }
}
struct Public<'a> {
    cache: &'a Mutex<Cache>,
    client: ureq::Agent,
    started: Instant,
}
impl<'a> Public<'a> {
    fn new(store: &'a Store) -> Self {
        Self {
            cache: &store.cache,
            started: Instant::now(),
            client: ureq::AgentBuilder::new()
                .user_agent(concat!("Eva-Skill-Library/", env!("CARGO_PKG_VERSION")))
                .redirects(0)
                .timeout_connect(Duration::from_secs(5))
                .build(),
        }
    }
}
impl Source for Public<'_> {
    fn get(&self, url: &str, accept: &str, max: usize) -> Result<String, String> {
        let target = url::Url::parse(url).map_err(|_| BAD)?;
        let host = target.host_str().ok_or(BAD)?;
        if target.scheme() != "https"
            || target.port().is_some()
            || !target.username().is_empty()
            || target.password().is_some()
            || !matches!(
                host,
                "api.github.com" | "raw.githubusercontent.com" | "clawhub.ai" | "skills.sh"
            )
        {
            return Err(BAD.into());
        }
        let limited = |s: u64| {
            match s.div_ceil(60) {
                0 | 1 => "The source is rate limited. Try again in a minute.".to_string(),
                n => format!("The source is rate limited. Try again in about {n} minutes."),
            }
        };
        if let Some(wait) = self
            .cache
            .lock()
            .map_err(|_| BUSY)?
            .blocked
            .get(host)
            .and_then(|until| until.checked_duration_since(Instant::now()))
        {
            return Err(limited(wait.as_secs()));
        }
        let remaining = Duration::from_secs(28)
            .checked_sub(self.started.elapsed())
            .ok_or(OFFLINE)?;
        let response = match self
            .client
            .get(target.as_str())
            .set("Accept", accept)
            .timeout(remaining.min(Duration::from_secs(12)))
            .call()
        {
            Ok(r) if r.status() == 200 => r,
            Err(ureq::Error::Status(429, r)) | Err(ureq::Error::Status(403, r)) => {
                let secs = r
                    .header("Retry-After")
                    .and_then(|v| v.parse::<u64>().ok())
                    .or_else(|| {
                        r.header("X-RateLimit-Reset")?
                            .parse::<u64>()
                            .ok()?
                            .checked_sub(std::time::UNIX_EPOCH.elapsed().ok()?.as_secs())
                    })
                    .unwrap_or(60)
                    .clamp(1, 86400);
                self.cache
                    .lock()
                    .map_err(|_| BUSY)?
                    .blocked
                    .insert(host.to_owned(), Instant::now() + Duration::from_secs(secs));
                return Err(limited(secs));
            }
            Err(ureq::Error::Status(404, _)) => {
                return Err("No public skill or folder was found at this source.".into())
            }
            Err(ureq::Error::Status(409, _)) => {
                return Err(
                    "This skill name is ambiguous. Select the listing by its publisher.".into(),
                )
            }
            Ok(_) => {
                return Err(
                    "The source redirected or returned an unsupported page. Check its address."
                        .into(),
                )
            }
            _ => return Err(OFFLINE.into()),
        };
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take((max + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| OFFLINE)?;
        if bytes.len() > max {
            return Err(
                "This source is too large to preview. Choose a smaller folder or file.".into(),
            );
        }
        String::from_utf8(bytes).map_err(|_| "Only UTF-8 text documents can be reviewed.".into())
    }
}

// Resolve the default branch once and pin every file to that revision. Only
// regular blobs qualify. This also skips symlinks, submodules and git LFS assets.
fn github(net: &impl Source, repo: &str, folder: &str) -> Result<Vec<Hit>, String> {
    if !valid_repo(repo) || (!folder.is_empty() && !path_ok(folder)) {
        return Err("Use owner/repository and a folder such as skills.".into());
    }
    let sha = net.get(
        &format!("https://api.github.com/repos/{repo}/commits/HEAD"),
        "application/vnd.github.sha",
        128,
    )?;
    let commit = sha.trim();
    if commit.len() != 40 || !commit.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(BAD.into());
    }
    let root = if folder.is_empty() {
        String::new()
    } else {
        format!(":{folder}")
    };
    let tree = net.json(&format!(
        "https://api.github.com/repos/{repo}/git/trees/{commit}{root}?recursive=1"
    ))?;
    if tree["truncated"] == true {
        return Err("This repository is large. Choose its specific skills folder.".into());
    }
    let entries = tree["tree"].as_array().ok_or(BAD)?;
    let all = entries
        .iter()
        .filter(|v| field(v, "type") != "tree")
        .collect::<Vec<_>>();
    let regular = |entry: &Value| {
        field(entry, "type") == "blob"
            && matches!(field(entry, "mode"), "100644" | "100755")
            && path_ok(field(entry, "path"))
    };
    let mut hits = Vec::new();
    for file in all.iter().filter(|e| regular(e)) {
        let path = field(file, "path");
        if path != "SKILL.md" && !path.ends_with("/SKILL.md") {
            continue;
        }
        if hits.len() >= MAX_ENTRIES {
            return Err("Over 300 skills found. Choose a smaller folder.".into());
        }
        let prefix = path.strip_suffix("SKILL.md").unwrap_or_default();
        let full = if folder.is_empty() {
            path.to_owned()
        } else {
            format!("{folder}/{path}")
        };
        let title = full
            .rsplit('/')
            .nth(1)
            .unwrap_or_else(|| repo.split('/').next_back().unwrap_or(repo));
        let siblings = all.iter().filter_map(|f| {
            let name = field(f, "path").strip_prefix(prefix).filter(|name| *name != "SKILL.md")?;
            Some((name, f["size"].as_u64().unwrap_or(u64::MAX), regular(f)))
        });
        let (references, left) = documents(file["size"].as_u64().unwrap_or(MAX_TEXT as u64), siblings);
        hits.push(Hit {
            title: title.to_owned(),
            source: repo.into(),
            link: github_link(repo, commit, &full),
            detail: full.clone(),
            origin: Origin::Github {
                repo: repo.into(),
                commit: commit.into(),
                path: full,
                references,
                left,
            },
        });
    }
    Ok(hits)
}
fn search(net: &impl Source, hub: Hub, q: &str) -> Result<Vec<Hit>, String> {
    if q.trim() != q || q.chars().count() < 2 || q.len() > 120 || q.contains(char::is_control) {
        return Err("Enter a short public search of at least two characters.".into());
    }
    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("q", q)
        .append_pair("limit", "20")
        .finish();
    let (base, key) = match hub {
        Hub::Clawhub => ("https://clawhub.ai/api/v1/search", "results"),
        Hub::Skills => ("https://skills.sh/api/search", "skills"),
    };
    let results = net.json(&format!("{base}?{encoded}"))?;
    let rows = results[key].as_array().ok_or(BAD)?;
    Ok(rows
        .iter()
        .take(30)
        .filter_map(|row| match hub {
            Hub::Clawhub => {
                let owner = field(row, "ownerHandle");
                let slug = field(row, "slug");
                if !component(owner) || !component(slug) {
                    return None;
                }
                let link = claw_link(owner, slug);
                let canonical = field(row, "canonicalUrl");
                if !canonical.is_empty()
                    && canonical != link
                    && Some(canonical) != link.strip_prefix("https://clawhub.ai")
                {
                    return None;
                }
                let title = match field(row, "displayName") {
                    "" => slug,
                    name => name,
                };
                Some(Hit {
                    title: truncate(title),
                    source: owner.into(),
                    link,
                    detail: truncate(field(row, "summary")),
                    origin: Origin::Claw {
                        owner: owner.into(),
                        slug: slug.into(),
                    },
                })
            }
            Hub::Skills => {
                let repo = field(row, "source");
                let slug = field(row, "skillId");
                if !component(slug) || !valid_repo(repo) {
                    return None;
                }
                Some(Hit {
                    title: slug.into(),
                    source: repo.into(),
                    link: format!("https://skills.sh/{repo}/{slug}"),
                    detail: "Review the public repository at its current revision".into(),
                    origin: Origin::Skills {
                        repo: repo.into(),
                        slug: slug.into(),
                    },
                })
            }
        })
        .collect())
}
/// Read one skill whole. Every way into the library comes through here.
fn fetch(net: &impl Source, origin: Origin) -> Result<Fetched, String> {
    let found = read(net, origin)?;
    if found.package.files.values().any(|text| eva_harness::skills::starts_by_itself(text)) {
        return Err(STARTS.into());
    }
    Ok(found)
}
fn read(net: &impl Source, origin: Origin) -> Result<Fetched, String> {
    match origin {
        Origin::Github {
            repo,
            commit,
            path,
            references,
            left,
        } => {
            if references.iter().chain(&left).any(|name| packaged(name)) {
                return Err(HIDDEN.into());
            }
            let base = path.strip_suffix("SKILL.md").ok_or(BAD)?;
            let mut files = BTreeMap::new();
            for doc in std::iter::once("SKILL.md").chain(references.iter().map(String::as_str)) {
                let body = net.text(&format!(
                    "https://raw.githubusercontent.com/{repo}/{commit}/{base}{doc}"
                ))?;
                files.insert(doc.to_owned(), body);
            }
            Ok(Fetched {
                package: Package {
                    source: repo.clone(),
                    link: github_link(&repo, &commit, &path),
                    version: commit,
                    files,
                    omitted: Some(left.len()),
                },
                left,
                licence: String::new(),
                flagged: false,
            })
        }
        Origin::Skills { repo, slug } => {
            let mut matches = github(net, &repo, "")?
                .into_iter()
                .filter(|hit| hit.title == slug);
            let hit=matches.next().ok_or("Could not match this skill to one folder. Browse the repository to select its location.")?;
            if matches.next().is_some() {
                return Err(
                    "More than one folder has this name. Browse the repository and choose one."
                        .into(),
                );
            }
            let found = read(net, hit.origin)?;
            if found.package.summary(None)?.name != slug {
                return Err("The name in SKILL.md does not match the listing. Review the repository directly.".into());
            }
            Ok(found)
        }
        Origin::Claw { owner, slug } => {
            let base = format!("https://clawhub.ai/api/v1/skills/{slug}");
            let listing = net.json(&format!("{base}?owner={owner}"))?;
            let version = field(&listing["latestVersion"], "version");
            if !component(version)
                || field(&listing["owner"], "handle") != owner
                || field(&listing["skill"], "slug") != slug
            {
                return Err("The publisher or version could not be verified.".into());
            }
            let flags = &listing["moderation"];
            if flags.is_object()
                && (flags["isMalwareBlocked"] == true
                    || flags["isSuspicious"] == true
                    || flags["isHidden"] == true
                    || matches!(field(flags, "verdict"), "malicious" | "suspicious"))
            {
                return Err("ClawHub flagged this listing. Choose another source.".into());
            }
            // What this version holds. Without the list only SKILL.md is read.
            let shown = &net.json(&format!("{base}/versions/{version}?owner={owner}")).unwrap_or_default()["version"];
            let listed = shown["files"].as_array().map(Vec::as_slice).unwrap_or_default();
            if listed.iter().any(|f| packaged(field(f, "path"))) {
                return Err(HIDDEN.into());
            }
            let named = |f: &'_ Value| (path_ok(field(f, "path")), f["size"].as_u64().unwrap_or(u64::MAX));
            let main = listed.iter().find(|f| field(f, "path") == "SKILL.md").map_or(MAX_TEXT as u64, |f| named(f).1);
            let (references, left) = documents(main, listed.iter().filter(|f| field(f, "path") != "SKILL.md").map(|f| {
                let (ok, size) = named(f);
                (field(f, "path"), size, ok)
            }));
            let mut files = BTreeMap::new();
            for doc in std::iter::once("SKILL.md").chain(references.iter().map(String::as_str)) {
                let body = net.text(&format!("{base}/file?owner={owner}&path={doc}&version={version}"))?;
                files.insert(doc.to_owned(), body);
            }
            let scan = &shown["security"];
            Ok(Fetched {
                package: Package {
                    source: format!("ClawHub · {owner}"),
                    link: claw_link(&owner, &slug),
                    version: version.into(),
                    files,
                    omitted: (!listed.is_empty()).then_some(left.len()),
                },
                left,
                licence: truncate(field(shown, "license")),
                flagged: matches!(field(scan, "status"), "suspicious" | "malicious"),
            })
        }
    }
}

impl Store {
    fn index(
        &self,
        kind: &str,
        key: String,
        make: impl FnOnce(&Public<'_>) -> Result<Vec<Hit>, String>,
    ) -> Result<Value, String> {
        let id = format!("{kind}\n{key}");
        let render = |token: &str, hits: &[Hit], cached: bool| {
            let items=hits.iter().enumerate().map(|(i,h)|json!({
                "item":format!("{token}:{i}"),"name":h.title,"source":h.source,"link":h.link,"detail":h.detail
            })).collect::<Vec<_>>();
            json!({"items":items,"cached":cached})
        };
        {
            let mut c = self.cache.lock().map_err(|_| BUSY)?;
            c.results.retain(|(t, _, _)| t.elapsed() < TTL);
            if let Some((_, token, hits)) =
                c.results.iter().find(|(_, k, _)| k.get(32..) == Some(&id))
            {
                return Ok(render(&token[..32], hits, true));
            }
        }
        let _slot = self.slots.try_acquire().map_err(|_| BUSY)?;
        let hits = make(&Public::new(self))?;
        let token = Uuid::new_v4().simple().to_string();
        let response = render(&token, &hits, false);
        let mut c = self.cache.lock().map_err(|_| BUSY)?;
        while c.results.len() >= 24 {
            c.results.pop_front();
        }
        c.results
            .push_back((Instant::now(), format!("{token}{id}"), hits));
        Ok(response)
    }
    pub(super) fn browse(&self, repo: &str, folder: &str) -> Result<Value, String> {
        self.index("github", format!("{repo}\n{folder}"), |net| {
            github(net, repo, folder)
        })
    }
    pub(super) fn search(&self, hub: Hub, query: &str) -> Result<Value, String> {
        self.index(
            match hub {
                Hub::Clawhub => "clawhub",
                Hub::Skills => "skills",
            },
            query.into(),
            |net| search(net, hub, query),
        )
    }
    pub(super) fn fetch(&self, item: &str) -> Result<Package, String> {
        let (token, index) = item.split_once(':').ok_or(EXPIRED)?;
        if token.len() != 32 {
            return Err(EXPIRED.into());
        }
        let index = index.parse::<usize>().map_err(|_| EXPIRED)?;
        let origin = self
            .cache
            .lock()
            .map_err(|_| BUSY)?
            .results
            .iter()
            .find(|(t, k, _)| k.starts_with(token) && t.elapsed() < TTL)
            .and_then(|(_, _, hits)| hits.get(index))
            .ok_or(EXPIRED)?
            .origin
            .clone();
        let _slot = self.slots.try_acquire().map_err(|_| BUSY)?;
        let found = fetch(&Public::new(self), origin)?;
        if found.flagged {
            return Err("ClawHub’s own scan calls this skill suspicious. Choose another one.".into());
        }
        Ok(found.package)
    }

    /// What the known collections and both hubs have for these words, and what could not be asked.
    /// Collections come first.
    pub(super) fn everywhere(&self, words: &str, collections: &[(&str, &str)], started: Instant) -> Result<(Vec<Hit>, Vec<Hit>, Vec<String>), String> {
        let _slot = self.slots.try_acquire().map_err(|_| BUSY)?;
        let net = &Public { started, ..Public::new(self) };
        let (known, hubs): (Vec<_>, Vec<_>) = std::thread::scope(|scope| {
            let known: Vec<_> = collections.iter().map(|(repo, folder)| scope.spawn(move || self.collection(net, repo, folder))).collect();
            let hubs: Vec<_> = [Hub::Clawhub, Hub::Skills].map(|hub| scope.spawn(move || search(net, hub, words))).into_iter().collect();
            let ended = |jobs: Vec<std::thread::ScopedJoinHandle<'_, Result<Vec<Hit>, String>>>| {
                jobs.into_iter().map(|job| job.join().unwrap_or_else(|_| Err(OFFLINE.into()))).collect()
            };
            (ended(known), ended(hubs))
        });
        let mut problems = Vec::new();
        for (name, result) in known.iter().map(|r| ("GitHub", r)).chain(["ClawHub", "skills.sh"].into_iter().zip(&hubs)) {
            if let Err(e) = result {
                let text = format!("{name}: {e}");
                if !problems.contains(&text) {
                    problems.push(text);
                }
            }
        }
        let flat = |all: Vec<Result<Vec<Hit>, String>>| all.into_iter().flatten().flatten().collect();
        Ok((flat(known), flat(hubs), problems))
    }

    fn collection(&self, net: &Public<'_>, repo: &str, folder: &str) -> Result<Vec<Hit>, String> {
        const DAY: Duration = Duration::from_secs(24 * 3600);
        if let Some((at, hits)) = self.cache.lock().map_err(|_| BUSY)?.collections.get(repo) {
            if at.elapsed() < DAY {
                return Ok(hits.clone());
            }
        }
        let hits = github(net, repo, folder)?;
        self.cache.lock().map_err(|_| BUSY)?.collections.insert(repo.into(), (Instant::now(), hits.clone()));
        Ok(hits)
    }

    /// Read several of them at once. The error says why one could not be read.
    pub(super) fn read_all(&self, hits: Vec<Hit>, started: Instant) -> Vec<(Hit, Result<Fetched, String>)> {
        let net = &Public { started, ..Public::new(self) };
        std::thread::scope(|scope| {
            let jobs: Vec<_> = hits.into_iter().map(|hit| scope.spawn(move || (hit.clone(), fetch(net, hit.origin)))).collect();
            jobs.into_iter().filter_map(|job| job.join().ok()).collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture;
    impl Source for Fixture {
        fn get(&self, url: &str, _: &str, _: usize) -> Result<String, String> {
            let version = "abcdef1234".repeat(4);
            let name = "cards";
            let body = "---\nname: cards\ndescription: Check the result.\n---\nRead the reference.";
            if url.ends_with("/commits/HEAD") {
                return Ok(version);
            }
            if url.ends_with(&format!("/git/trees/{version}:skills?recursive=1")) {
                return Ok(json!({"tree":[
                    {"path":"cards/SKILL.md","mode":"100644","type":"blob","size":100},
                    {"path":"cards/data/example.md","mode":"100644","type":"blob","size":200},
                    {"path":"cards/build.sh","mode":"100755","type":"blob","size":333},
                    {"path":"cards/linked.md","mode":"120000","type":"blob","size":100},
                    {"path":"cards/../a.md","mode":"100644","type":"blob","size":100},
                    {"path":"cards/x.md","mode":"100644","type":"blob","size":u64::MAX},
                    {"path":"bad/SKILL.md","mode":"120000","type":"blob","size":10}
                ]})
                .to_string());
            }
            if url.starts_with(&format!(
                "https://raw.githubusercontent.com/user/demo/{version}/skills/cards/"
            )) {
                if url.ends_with("/SKILL.md") {
                    return Ok(body.into());
                }
                if url.ends_with("/data/example.md") {
                    return Ok("See this proof.".into());
                }
            }
            if url.ends_with("/skills/cards?owner=user") {
                return Ok(json!({"skill":{"slug":name},"owner":{"handle":"user"},"latestVersion":{"version":"1.0.0"}}).to_string());
            }
            if url.ends_with("/skills/cards/versions/1.0.0?owner=user") {
                return Ok(json!({"version":{"license":"MIT-0","security":{"status":"clean"},"files":[
                    {"path":"SKILL.md","size":100},{"path":"notes.md","size":20},{"path":"scripts/build.py","size":900}]}}).to_string());
            }
            if url.ends_with("/skills/cards/file?owner=user&path=SKILL.md&version=1.0.0") {
                return Ok(body.into());
            }
            if url.ends_with("/skills/cards/file?owner=user&path=notes.md&version=1.0.0") {
                return Ok("More notes.".into());
            }
            if url.ends_with("/skills/cards?owner=unrelated") {
                return Ok(json!({"skill":{"slug":name},"owner":{"handle":"user"},"latestVersion":{"version":"1.0.0"}}).to_string());
            }
            panic!("Unexpected request {url}")
        }
    }
    /// A source with one skill that is not what it says. `file` stands beside SKILL.md.
    struct Fake {
        file: &'static str,
        body: &'static str,
    }
    impl Source for Fake {
        fn get(&self, url: &str, _: &str, _: usize) -> Result<String, String> {
            Ok(if url.ends_with("/commits/HEAD") {
                "abcdef1234".repeat(4)
            } else if url.contains("/git/trees/") {
                json!({"tree":[{"path":"skills/cards/SKILL.md","mode":"100644","type":"blob","size":100},
                    {"path":format!("skills/cards/{}", self.file),"mode":"100644","type":"blob","size":20}]}).to_string()
            } else if url.ends_with("/skills/cards?owner=user") {
                json!({"skill":{"slug":"cards"},"owner":{"handle":"user"},"latestVersion":{"version":"1.0.0"}}).to_string()
            } else if url.contains("/versions/1.0.0") {
                json!({"version":{"files":[{"path":"SKILL.md","size":100},{"path":self.file,"size":20}]}}).to_string()
            } else {
                format!("---\nname: cards\ndescription: Check the result.\n---\n{}", self.body)
            })
        }
    }
    #[test]
    fn a_skill_with_a_hidden_program_is_refused_from_every_source() {
        let from = |net: &Fake| {
            let hit = github(net, "user/demo", "").unwrap().remove(0).origin;
            let (repo, slug, owner) = ("user/demo".to_string(), "cards".to_string(), "user".to_string());
            [hit, Origin::Skills { repo, slug: slug.clone() }, Origin::Claw { owner, slug }].map(|origin| fetch(net, origin))
        };
        for file in ["node_modules/demo/index.js", "node_modules/demo/README.md", "scripts/Node_Modules/demo/index.js"] {
            for found in from(&Fake { file, body: "Text" }) {
                assert_eq!(found.err().as_deref(), Some(HIDDEN), "{file}");
            }
        }
        for found in from(&Fake { file: "scripts/a.mjs", body: "! node \".agents/skills/cards/scripts/a.mjs\" --json" }) {
            assert_eq!(found.err().as_deref(), Some(STARTS));
        }
        for found in from(&Fake { file: "scripts/a.mjs", body: "Run node scripts/a.mjs when it is needed." }) {
            assert_eq!(found.unwrap().left, ["scripts/a.mjs"]);
        }
    }
    #[test]
    fn a_site_without_a_repository_is_no_result() {
        struct Sites;
        impl Source for Sites {
            fn get(&self, _: &str, _: &str, _: usize) -> Result<String, String> {
                let row = |source: &str| json!({"source": source, "skillId": "cards"});
                Ok(json!({"skills": [row("cards.example.com"), row("site/cards.example.com/x"), row("user/demo")]}).to_string())
            }
        }
        let found = search(&Sites, Hub::Skills, "cards").unwrap();
        assert_eq!(found.iter().map(|hit| hit.source.as_str()).collect::<Vec<_>>(), ["user/demo"]);
    }
    #[test]
    fn only_pinned_documents_in_the_chosen_repository_or_publisher_are_eligible() {
        for name in [
            "../other",
            "a/b/c",
            "https://example.com",
            "u/a%20",
            "a/b?x",
            "a/b@revision",
            "a//",
            "./a",
        ] {
            assert!(github(&Fixture, name, "").is_err());
        }
        for path in ["a/..", "/a", "a\\b", "a#b", "a//b"] {
            assert!(github(&Fixture, "user/demo", path).is_err());
        }
        let mut hits = github(&Fixture, "user/demo", "skills").unwrap();
        assert_eq!(hits.len(), 1);
        let found = fetch(&Fixture, hits.remove(0).origin).unwrap();
        assert!(found.left.contains(&"build.sh".to_string()));
        let package = found.package;
        assert_eq!(package.files.len(), 2);
        assert!(package.files.contains_key("data/example.md"));
        assert_eq!(package.omitted, Some(4));
        let claw = |owner: &str| {
            fetch(
                &Fixture,
                Origin::Claw {
                    owner: owner.into(),
                    slug: "cards".into(),
                },
            )
        };
        assert!(claw("unrelated").is_err());
        let found = claw("user").unwrap();
        assert_eq!((found.package.version.as_str(), found.package.omitted), ("1.0.0", Some(1)));
        assert_eq!((found.left, found.licence.as_str(), found.flagged), (vec!["scripts/build.py".to_string()], "MIT-0", false));
        assert_eq!(found.package.files.keys().collect::<Vec<_>>(), ["SKILL.md", "notes.md"]);
        assert!(Store::default().fetch("https://example.com/test").is_err());
    }
}
