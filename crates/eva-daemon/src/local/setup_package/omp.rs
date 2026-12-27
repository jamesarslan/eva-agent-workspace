//! Insert only named model roles. Preserve the surrounding config byte-for-byte.
//! An unfamiliar YAML layout requires a manual merge, never a rewrite.
use super::*;
use std::fs;
use std::io::Write;

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Preset {
    pub name: String,
    model_roles: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thinking_level: Option<String>,
}

pub(super) fn selector(db: &EvaDb, value: &str) -> bool {
    omp_work::valid_model_selector(value)
        && !value.contains("//")
        && !value.contains("../")
        && !value.ends_with('/')
        && !value.contains(":/")
        && value.split('/').all(|s| clean(db, s))
}

impl Preset {
    pub fn valid(&self, db: &EvaDb) -> bool {
        omp_work::valid_name(&self.name)
            && clean(db, &self.name)
            && !self.model_roles.is_empty()
            && self.model_roles.iter().all(|(role, model)| {
                matches!(
                    role.as_str(),
                    "default"
                        | "smol"
                        | "tiny"
                        | "slow"
                        | "fast"
                        | "plan"
                        | "task"
                        | "vision"
                        | "image"
                        | "widget"
                        | "web"
                        | "memory"
                        | "work"
                        | "advisor"
                        | "secondary"
                        | "orchestrator"
                        | "thinker"
                        | "review"
                        | "reviewer"
                        | "validator"
                        | "commit"
                        | "judge"
                ) && selector(db, model)
            })
            && self.thinking_level.as_deref().is_none_or(|v| {
                matches!(
                    v,
                    "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "auto"
                )
            })
    }

    fn summary(&self) -> String {
        let roles = self
            .model_roles
            .iter()
            .map(|(key, value)| format!("{key} = {value}"))
            .collect::<Vec<_>>()
            .join(", ");
        let thinking = self
            .thinking_level
            .as_ref()
            .map(|s| format!(" · {s}"))
            .unwrap_or_default();
        format!("OMP config.yml · {} · {roles}{thinking}", self.name)
    }
}

/// The models OMP uses when no preset is chosen.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Defaults {
    model_roles: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thinking_level: Option<String>,
}

impl Defaults {
    /// The same roles, models and levels as a preset may use.
    fn as_preset(&self) -> Preset {
        Preset {
            name: DEFAULTS_NAME.into(),
            model_roles: self.model_roles.clone(),
            thinking_level: self.thinking_level.clone(),
        }
    }

    pub fn valid(&self, db: &EvaDb) -> bool {
        self.as_preset().valid(db)
    }
}

const DEFAULTS_NAME: &str = "OMP default models";

/// What OMP on this computer answered about its own sign-ins.
pub(crate) enum Providers {
    NotInstalled,
    /// OMP was not asked, or could not answer.
    Unknown,
    /// Names of the providers OMP lists models for.
    Listed(BTreeSet<String>),
}

pub(super) struct Config {
    path: Option<PathBuf>,
    original: Option<String>,
}

fn error() -> LocalError {
    LocalError::Conflict("Check access to the OMP config.yml file and try again.".into())
}

impl Config {
    pub fn read(path: Option<PathBuf>) -> Result<Self, LocalError> {
        let original = match path.as_deref().map(fs::symlink_metadata) {
            None => None,
            Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => None,
            Some(Ok(info)) if info.is_file() && info.len() <= 4 * 1024 * 1024 => {
                Some(fs::read_to_string(path.as_ref().unwrap()).map_err(|_| error())?)
            }
            _ => return Err(error()),
        };
        Ok(Self { path, original })
    }

    pub fn presets(&self) -> Vec<Preset> {
        parse(self.original.as_deref().unwrap_or_default())
    }

    /// The models OMP uses without a preset. They sit at the top level of its file, so read them
    /// with the same parser as a preset, which never returns a key or an address.
    pub fn defaults(&self) -> Option<Defaults> {
        parse_defaults(self.original.as_deref().unwrap_or_default())
    }

    pub fn write(&self, text: &str) -> Result<(), LocalError> {
        let path = self.path.as_deref().ok_or_else(error)?;
        let parent = path.parent().ok_or_else(error)?;
        fs::create_dir_all(parent).map_err(|_| error())?;
        let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|_| error())?;
        temp.write_all(text.as_bytes()).map_err(|_| error())?;
        temp.as_file().sync_all().map_err(|_| error())?;
        if Self::read(self.path.clone())?.original != self.original {
            return Err(LocalError::Conflict(CHANGED.into()));
        }
        if self.original.is_some() {
            temp.persist(path).map_err(|_| error())?;
        } else {
            temp.persist_noclobber(path).map_err(|_| error())?;
        }
        Ok(())
    }
}

fn parse(text: &str) -> Vec<Preset> {
    eva_local::presets::parse_omp_presets(text)
        .into_iter()
        .map(|p| Preset {
            name: p.name,
            model_roles: p.model_roles,
            thinking_level: p.thinking_level,
        })
        .collect()
}

/// Top-level lines that set OMP's own default models and thinking level.
fn default_lines(text: &str) -> Vec<&str> {
    let mut wanted = false;
    text.lines()
        .filter(|line| {
            if !line.trim().is_empty() && !line.starts_with([' ', '#']) {
                wanted = ["modelRoles:", "roles:", "defaultThinkingLevel:"]
                    .iter()
                    .any(|key| line.starts_with(key));
            }
            wanted
        })
        .collect()
}

fn parse_defaults(text: &str) -> Option<Defaults> {
    let mut preset = String::from("modelPresets:\n  defaults:\n");
    for line in default_lines(text) {
        preset.push_str(&format!("    {line}\n"));
    }
    let found = parse(&preset).into_iter().next()?;
    (!found.model_roles.is_empty()).then_some(Defaults {
        model_roles: found.model_roles,
        thinking_level: found.thinking_level,
    })
}

/// Add default models to a file that has none. A file in another layout stays as it is.
fn append_defaults(text: &str, defaults: &Defaults) -> Option<String> {
    let block_mapping = text.lines().all(|line| {
        line.trim().is_empty()
            || line.starts_with([' ', '#', '-'])
            || line.split_once(':').is_some_and(|(key, _)| {
                key.chars().all(|c| c.is_alphanumeric() || "$._-".contains(c))
            })
    });
    if !block_mapping || !default_lines(text).is_empty() {
        return None;
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut output = text.to_owned();
    if !output.is_empty() && !output.ends_with('\n') {
        output.push_str(nl);
    }
    output.push_str(&format!("modelRoles:{nl}"));
    for (role, model) in &defaults.model_roles {
        output.push_str(&format!("  {role}: \"{model}\"{nl}"));
    }
    if let Some(level) = &defaults.thinking_level {
        output.push_str(&format!("defaultThinkingLevel: \"{level}\"{nl}"));
    }
    (parse_defaults(&output).as_ref() == Some(defaults) && parse(&output) == parse(text))
        .then_some(output)
}

// Accept the block form used by OMP. Never infer indentation from a comment,
// insert into a nonempty inline map, or reintroduce a deleted (null) key.
fn insert(text: &str, presets: &[&Preset]) -> Option<String> {
    let mut at = None;
    let mut empty_map = None;
    let mut indent = None;
    let mut offset = 0;
    let mut in_presets = false;
    let mut allow_sequence = false;
    for raw in text.split_inclusive('\n') {
        offset += raw.len();
        let line = raw.trim_end();
        let item = line.trim_start();
        if item.is_empty() || item.starts_with('#') {
            continue;
        }
        let spaces = line.len() - item.len();
        if !line[..spaces].bytes().all(|b| b == b' ') {
            return None;
        }
        if spaces == 0 {
            // OMP can emit a block sequence flush with its parent key, e.g.
            // "disabledProviders:\n- provider". It belongs to the previous
            // setting and must not affect the preset map or its indentation.
            if line == "-" || line.starts_with("- ") {
                if !allow_sequence {
                    return None;
                }
                continue;
            }
            in_presets = false;
            if line == "---" && offset == raw.len() {
                continue;
            }
            let (key, tail) = line.split_once(':')?;
            if key != "$schema"
                && !key
                    .chars()
                    .all(|c| c.is_alphanumeric() || "._-".contains(c))
            {
                return None;
            }
            let block = tail.trim().is_empty() || tail.trim_start().starts_with('#');
            let is_presets = matches!(key, "modelPresets" | "presets");
            allow_sequence = block && !is_presets;
            if is_presets {
                if at.is_some() {
                    return None;
                }
                if tail.trim() == "{}" {
                    let start = offset - raw.len() + key.len() + 1;
                    empty_map = Some(start..start + tail.len());
                } else if !block {
                    return None;
                }
                at = Some(offset);
                in_presets = true;
            }
        } else if in_presets {
            let width = *indent.get_or_insert(spaces);
            if spaces < width || width > 16 {
                return None;
            }
            if spaces == width {
                if item == "-" || item.starts_with("- ") {
                    return None;
                }
                let key = item.split_once(':')?.0.trim().trim_matches(['"', '\'']);
                if !key
                    .chars()
                    .all(|c| c.is_alphanumeric() || " ._-".contains(c))
                    || presets.iter().any(|p| p.name.eq_ignore_ascii_case(key))
                {
                    return None;
                }
            }
        }
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let point = at.unwrap_or(text.len());
    let mut output = text[..point].to_string();
    if let Some(range) = empty_map {
        output.replace_range(range, "");
    }
    if !output.is_empty() && !output.ends_with('\n') {
        output.push_str(nl);
    }
    if at.is_none() {
        output.push_str("modelPresets:");
        output.push_str(nl);
    }
    let pad = " ".repeat(indent.unwrap_or(2));
    // All interpolated values have a closed character set and cannot contain quotes or escapes.
    for p in presets {
        output.push_str(&format!("{pad}\"{}\":{nl}{pad}  modelRoles:{nl}", p.name));
        for (role, model) in &p.model_roles {
            output.push_str(&format!("{pad}    {role}: \"{model}\"{nl}"));
        }
        if let Some(level) = &p.thinking_level {
            output.push_str(&format!("{pad}  defaultThinkingLevel: \"{level}\"{nl}"));
        }
    }
    output.push_str(&text[point..]);
    let parsed = parse(&output);
    (presets.iter().all(|p| parsed.contains(p)) && parse(text).iter().all(|p| parsed.contains(p)))
        .then_some(output)
}

pub(super) fn plan(
    db: &EvaDb,
    tx: &Transaction<'_>,
    file: &Config,
    package: &Package,
    plan: &mut Plan,
    apply: bool,
    actor: &str,
) -> Result<Option<String>, LocalError> {
    let existing = file.presets();
    let mut seen = BTreeSet::new();
    let mut new = Vec::new();
    let mut matched = false;
    let work = &package.omp_work_preset;
    for p in &package.omp_presets {
        if !seen.insert(p.name.to_lowercase()) {
            return Err(invalid());
        }
        if existing.contains(p) {
            plan.keep.push(format!("OMP · {}", p.name));
            matched |= &p.name == work;
        } else if existing
            .iter()
            .any(|old| old.name.eq_ignore_ascii_case(&p.name))
        {
            plan.reconnect
                .push(format!("OMP · {} already has different settings", p.name));
        } else {
            new.push(p);
        }
    }
    let change = if new.is_empty() {
        None
    } else {
        file.path
            .as_deref()
            .filter(|path| path.is_absolute())
            .and_then(|_| insert(file.original.as_deref().unwrap_or(""), &new))
    };
    for p in new {
        if change.is_some() {
            plan.add.push(p.summary());
            matched |= &p.name == work;
        } else {
            plan.reconnect
                .push(format!("Merge {} manually", p.summary()));
        }
    }
    let change = plan_defaults(file, package, plan, change);

    if !work.is_empty() {
        if !seen.contains(&work.to_lowercase()) && !selector(db, work) {
            return Err(invalid());
        }
        let saved: String = shared::read_setting(tx, omp_work::KEY)?;
        let label = format!("OMP Work default · {work}");
        if saved == *work && matched {
            plan.keep.push(label);
        } else if !saved.is_empty()
            || !matched
            || shared::all(tx)?
                .iter()
                .any(|m| shared_provider_preset_id(m) == *work)
        {
            plan.reconnect.push(format!("Review {label} in Models"));
        } else {
            plan.add.push(label);
            if apply {
                shared::write_setting(tx, omp_work::KEY, work, actor)?;
            }
        }
    }
    Ok(change)
}

/// Add OMP's default models only when OMP has none here. Returns the file text to write.
fn plan_defaults(
    file: &Config,
    package: &Package,
    plan: &mut Plan,
    change: Option<String>,
) -> Option<String> {
    let Some(wanted) = &package.omp_default_roles else {
        return change;
    };
    let row = wanted.as_preset().summary();
    match file.defaults() {
        Some(here) if &here == wanted => plan.keep.push(row),
        Some(_) => plan
            .reconnect
            .push(format!("{row} · OMP already uses other default models here")),
        None => {
            let base = change.as_deref().or(file.original.as_deref()).unwrap_or_default();
            let text = file
                .path
                .as_deref()
                .filter(|path| path.is_absolute())
                .and_then(|_| append_defaults(base, wanted));
            if text.is_some() {
                plan.add.push(row);
                return text;
            }
            plan.reconnect.push(format!("Merge {row} manually"));
        }
    }
    change
}

/// Providers named by the OMP choices in a file, with the number of choices that need each.
fn needed_providers(package: &Package) -> BTreeMap<&str, usize> {
    let presets = package.omp_presets.iter().map(|p| &p.model_roles);
    let defaults = package.omp_default_roles.iter().map(|d| &d.model_roles);
    let mut needed = BTreeMap::new();
    for roles in presets.chain(defaults) {
        let providers: BTreeSet<_> = roles
            .values()
            .filter_map(|model| model.split_once('/'))
            .map(|(provider, _)| provider)
            .collect();
        for provider in providers {
            *needed.entry(provider).or_default() += 1;
        }
    }
    needed
}

pub(super) fn uses_providers(package: &Package) -> bool {
    !needed_providers(package).is_empty()
}

/// Name every OMP provider the imported choices need and OMP cannot use here yet.
pub(super) fn plan_providers(package: &Package, here: &Providers, plan: &mut Plan) {
    let needed = needed_providers(package);
    if needed.is_empty() {
        return;
    }
    let names = || needed.keys().copied().collect::<Vec<_>>().join(", ");
    match here {
        Providers::NotInstalled => plan.reconnect.push(format!(
            "OMP · not installed on this computer. Install it, then sign in to {}",
            names()
        )),
        Providers::Unknown => plan.reconnect.push(format!(
            "OMP providers · not checked. Check these in OMP: {}",
            names()
        )),
        Providers::Listed(listed) => {
            for (provider, count) in needed.iter().filter(|(p, _)| !listed.contains(**p)) {
                let used = if *count == 1 { "1 choice".into() } else { format!("{count} choices") };
                plan.reconnect.push(format!(
                    "OMP provider · {provider} · used by {used}. Sign in to it in OMP, or add it to OMP's models file"
                ));
            }
        }
    }
}
