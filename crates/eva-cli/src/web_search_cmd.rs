//! Web tools of the command line: one configuration for `eva chat`, `eva run` and `eva mcp`, and
//! `eva settings set web.search`, which changes the choice the running Eva uses as well.

use std::path::Path;

use eva_webtools::search::SEARCH_FILE;
use eva_webtools::{FirecrawlConfig, SearchChoice, SearchUse, WebConfig};

use crate::settings_cmd::{EffectiveSettings, SourcedValue, ValueSource};

pub(crate) const SEARCH: &str = "web.search";
pub(crate) const SEARXNG: &str = "web.searxng_url";

/// The reader of `settings.toml` with the search choice of the Eva data folder.
pub(crate) fn web_config(settings: &EffectiveSettings) -> WebConfig {
    web_config_in(settings, &crate::base::resolve_eva_home())
}

/// Search preferences are shared with the daemon even if settings.toml is in a legacy plugin store.
pub(crate) fn web_config_in(settings: &EffectiveSettings, runtime: &Path) -> WebConfig {
    let mut config = WebConfig { allowed_hosts: settings.web_allow_hosts.value.clone(), ..WebConfig::default() };
    if let Some(url) = settings.web_reader_url.value.as_deref() {
        let key = settings.web_reader_key_env.value.as_deref().and_then(eva_router::own_key);
        config.firecrawl = Some(FirecrawlConfig::new(url).with_api_key(key.unwrap_or_default()));
    }
    config.with_owner_browser(runtime, eva_router::own_key).with_search(SearchChoice::load(runtime))
}

/// Change one of the two settings; `None` puts it back to its default. Returns the saved value.
pub(crate) fn change(dir: &Path, name: &str, value: Option<&str>) -> Result<String, String> {
    // A damaged file is replaced: saving again is what its error message asks for.
    let old = SearchChoice::load(dir);
    let choice = if name == SEARCH {
        SearchChoice::new(value.map_or(Ok(SearchUse::Auto), SearchUse::parse)?, &old.searxng_url)?
    } else {
        SearchChoice::new(old.sources, value.unwrap_or(""))?
    };
    choice.save(dir)?;
    Ok(if name == SEARCH { choice.sources.as_str().to_owned() } else { choice.searxng_url })
}

/// Both settings with where they come from, for `eva settings show`.
pub(crate) fn shown(dir: &Path) -> Result<(SourcedValue<String>, SourcedValue<Option<String>>), String> {
    let choice = SearchChoice::read(dir)?;
    let source = |default: bool| {
        if default || !dir.join(SEARCH_FILE).is_file() { ValueSource::Default } else { ValueSource::SettingsFile }
    };
    let address = Some(choice.searxng_url).filter(|url| !url.is_empty());
    Ok((
        SourcedValue { value: choice.sources.as_str().to_owned(), source: source(choice.sources == SearchUse::Auto) },
        SourcedValue { source: source(address.is_none()), value: address },
    ))
}
