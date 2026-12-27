//! The row of the menu that a person names in a sentence, such as "gemini 4 neon", for a card that
//! then shows it as chosen. Only models of Eva Native: they are the ones with its tools.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Named {
    pub(crate) account: String,
    pub(crate) model: String,
    pub(crate) name: String,
    /// The levels it takes, weakest first, and the one it uses without a choice.
    pub(crate) levels: Vec<String>,
    pub(crate) usual: String,
}

pub(super) fn squeezed(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

pub(super) fn native(account: &Account, row: &MenuModel) -> bool {
    row.route.as_ref().map_or(account.engine == "harness", |route| route.work.harness == "eva")
}

pub(super) fn named(account: &Account, row: &MenuModel) -> Named {
    Named {
        account: account.id.clone(),
        model: row.id.clone(),
        name: row.called(),
        levels: row.efforts.clone(),
        usual: if row.effort.is_empty() { &row.default_effort } else { &row.effort }.clone(),
    }
}

/// The words are the name of the account or its first words, such as "google" for Google Vertex.
fn names_account(account: &Account, wanted: &str) -> bool {
    let words: Vec<&str> = account.name.split_whitespace().collect();
    (1..=words.len()).any(|n| squeezed(&words[..n].concat()) == wanted)
}

/// How well `row` fits, or nothing. The whole name counts most, then the account, then a part of the name.
fn fit(account: &Account, row: &MenuModel, wanted: &str, words: &[String]) -> Option<u8> {
    let names = [&row.called(), &row.detail, &row.model, &row.id].map(|name| squeezed(name));
    if names.iter().any(|name| name == wanted) {
        return Some(BY_NAME);
    }
    if names_account(account, wanted) {
        return Some(BY_ACCOUNT);
    }
    if names.iter().any(|name| name.contains(wanted)) {
        return Some(BY_PART);
    }
    let all = format!("{} {}", squeezed(&account.name), names.join(" "));
    words.iter().all(|word| all.contains(word.as_str())).then_some(BY_WORDS)
}

const BY_NAME: u8 = 3;
const BY_ACCOUNT: u8 = 2;
const BY_PART: u8 = 1;
const BY_WORDS: u8 = 0;

pub(super) fn best(accounts: &[Account], text: &str) -> Option<Named> {
    let wanted = squeezed(text);
    let words: Vec<String> = text.split_whitespace().map(squeezed).filter(|w| !w.is_empty()).collect();
    if wanted.is_empty() {
        return None;
    }
    let mut found: Option<((u8, bool, bool, std::cmp::Reverse<usize>), Named)> = None;
    for account in accounts {
        for row in account.models.iter().filter(|row| !row.id.is_empty() && native(account, row)) {
            let Some(fit) = fit(account, row, &wanted, &words) else { continue };
            // An account names its own model first, so there the order counts and not the length.
            let length = if fit == BY_ACCOUNT { 0 } else { row.called().len() };
            let rank = (fit, account.state == "ready", row.on, std::cmp::Reverse(length));
            // The first of equals stays: the menu puts the accounts a person uses most in front.
            if found.as_ref().is_none_or(|(old, _)| rank > *old) {
                found = Some((rank, named(account, row)));
            }
        }
    }
    found.map(|(_, named)| named)
}

/// The model that these words name.
pub(crate) fn by_words(cfg: &EvaConfig, db: &EvaDb, words: &str) -> Option<Named> {
    best(&Facts::read(cfg, db, omp_caps(false)).ok()?.accounts(), words)
}

/// The row of a model of Eva Native by its place in the order of models.
pub(crate) fn of_lane(cfg: &EvaConfig, db: &EvaDb, lane: &str) -> Option<Named> {
    let preset = format!("lane:{lane}");
    let accounts = Facts::read(cfg, db, omp_caps(false)).ok()?.accounts();
    accounts.iter().find_map(|account| {
        let uses = |row: &&MenuModel| row.route.as_ref().is_some_and(|route| route.work.preset == preset);
        account.models.iter().find(uses).map(|row| named(account, row))
    })
}

/// The models of Eva Native that are switched on in the menu, for somebody who sees only their names.
/// So each has a name of its own, and one on a server of the owner says which server that is. The
/// models with these presets come first, then the servers of the owner.
pub(crate) fn offered(cfg: &EvaConfig, db: &EvaDb, first: &[String]) -> Vec<(String, Named)> {
    Facts::read(cfg, db, omp_caps(false)).map(|facts| own_names(&facts.accounts(), first)).unwrap_or_default()
}

fn own_names(accounts: &[Account], first: &[String]) -> Vec<(String, Named)> {
    let place = |row: &MenuModel| row.route.as_ref().and_then(|route| first.iter().position(|preset| *preset == route.work.preset));
    let mut rows: Vec<(&Account, &MenuModel)> = Vec::new();
    for account in accounts.iter().filter(|account| account.engine == "harness") {
        let usable = |row: &&MenuModel| !row.id.is_empty() && native(account, row) && (place(row).is_some() || (row.on && account.state == "ready"));
        rows.extend(account.models.iter().filter(usable).map(|row| (account, row)));
    }
    rows.sort_by_key(|(account, row)| (place(row).unwrap_or(usize::MAX), !account.local));
    let mut taken = HashSet::new();
    let mut all = Vec::new();
    for (account, row) in &rows {
        let called = row.called();
        let alone = rows.iter().filter(|(_, other)| squeezed(&other.called()) == squeezed(&called)).count() == 1;
        let name = match (account.local, row.detail.is_empty()) {
            // What the owner calls this server in the settings file.
            (true, false) if !alone => row.detail.clone(),
            (true, true) if squeezed(&account.name) != squeezed(&called) => format!("{called} ({})", account.name),
            (false, _) if !alone => format!("{called} ({})", account.name),
            _ => called,
        };
        if taken.insert(squeezed(&name)) {
            all.push((name, named(account, row)));
        }
    }
    all
}

/// How a session starts with a row of the menu: preset and `agent_model`.
pub(crate) fn work_choice(cfg: &EvaConfig, db: &EvaDb, actor: &str, row: (&str, &str), effort: &str) -> Result<(String, String), String> {
    let pick = choose(cfg, db, actor, row.0, row.1, effort).map_err(|e| e.to_string())?;
    if pick.route.work.harness != "eva" {
        return Err("Choose a model of Eva Native. The others bring their own tools.".into());
    }
    Ok(pick.work_fields())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, engine: &'static str, rows: &[(&str, &str, bool)]) -> Account {
        let model = |(id, name, on): &(&str, &str, bool)| MenuModel {
            id: id.to_string(), model: id.to_string(), name: name.to_string(), on: *on, ..Default::default()
        };
        Account { id: id.into(), name: id.into(), engine, state: "ready", models: rows.iter().map(model).collect(), ..Default::default() }
    }

    #[test]
    fn the_words_of_a_person_find_the_right_row() {
        let accounts = [
            account("omp", "omp", &[("gemini-4-neon", "Gemini 4 Neon", true)]),
            account("router", "harness", &[("google/gemini-4-neon", "Google: Gemini 4 Neon", false), ("qwen/qwen4-max", "Qwen4 Max", true)]),
            account("google", "harness", &[("neon", "Gemini 4 Neon", true), ("argon", "Gemini 4 Argon", true)]),
            account("local", "harness", &[("muse-glimmer-1.5-30b", "", true)]),
        ];
        let find = |words: &str| best(&accounts, words).map(|found| (found.account, found.model));
        let is = |account: &str, model: &str| Some((account.to_string(), model.to_string()));
        for words in ["gemini 4 neon", "Gemini-4-Neon", "gemini4neon", "neon"] {
            assert_eq!(find(words), is("google", "neon"), "{words}");
        }
        assert_eq!(find("router gemini neon"), is("router", "google/gemini-4-neon"));
        assert_eq!(find("muse glimmer"), is("local", "muse-glimmer-1.5-30b"));
        assert_eq!(find("qwen4 max"), is("router", "qwen/qwen4-max"));
        assert_eq!(find("claude"), None);
        assert_eq!(find(" "), None);
    }

    #[test]
    fn the_same_model_on_three_servers_has_three_names_and_each_starts_its_own() {
        let same = [("muse-glimmer-1.5-30b", "", true)];
        let mut accounts = [
            account("google", "harness", &[("neon", "Gemini 4 Neon", true), ("argon", "Gemini 4 Argon", false)]),
            account("gpu-box", "harness", &same),
            account("desk", "harness", &same),
            account("local", "harness", &same),
            account("omp", "omp", &same),
            account("away", "harness", &same),
            account("laptop", "harness", &[("muse-glimmer", "", true)]),
        ];
        for at in [1, 2, 3, 6] {
            accounts[at].local = true;
        }
        accounts[1].name = "Muse - GPU box".into();
        accounts[2].name = "Muse - Desk".into();
        accounts[3].models[0].detail = "Small Muse of this computer".into();
        accounts[3].models[0].route = Some(Route { work: WorkRoute { harness: "eva".into(), preset: "lane:own".into(), ..Default::default() }, ..Default::default() });
        accounts[5].state = "sign_in";
        let offered = own_names(&accounts, &["lane:own".into()]);
        let all: Vec<_> = offered.iter().map(|(name, row)| (name.as_str(), row.account.as_str())).collect();
        assert_eq!(all, [
            ("Small Muse of this computer", "local"),
            ("Muse Glimmer 1.5 30B (Muse - GPU box)", "gpu-box"),
            ("Muse Glimmer 1.5 30B (Muse - Desk)", "desk"),
            ("Muse Glimmer (laptop)", "laptop"),
            ("Gemini 4 Neon", "google"),
        ]);
    }

    #[test]
    fn the_name_of_an_account_means_the_model_it_was_set_up_with() {
        let mut accounts = [
            account("openrouter", "harness", &[
                ("openai/gpt-oss-120b", "gpt-oss-120b", true), ("openrouter/auto", "Auto Router", true),
                ("google/gemini-helium", "Gemini Helium", true), ("moonshotai/kimi-k3", "Kimi K3", true),
            ]),
            account("google", "harness", &[("vertex", "Gemini 4 Neon", true)]),
        ];
        accounts[0].name = "OpenRouter".into();
        accounts[1].name = "Google Vertex".into();
        let find = |words: &str| best(&accounts, words).map(|found| found.model).unwrap_or_default();
        assert_eq!((find("openrouter").as_str(), find("Open Router").as_str()), ("openai/gpt-oss-120b", "openai/gpt-oss-120b"));
        assert_eq!((find("google").as_str(), find("google vertex").as_str()), ("vertex", "vertex"));
        assert_eq!((find("auto router").as_str(), find("kimi").as_str()), ("openrouter/auto", "moonshotai/kimi-k3"));
        assert_eq!(find("openrouter gemini"), "google/gemini-helium");
    }
}
