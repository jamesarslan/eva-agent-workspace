//! API keys that are already set where Eva runs. Eva lists their names and never a value, and an
//! account that uses one saves only the name. Each name belongs to one fixed service, so a saved
//! reference can never send a key anywhere else.
use super::*;

const PREFIX: &str = "env:";

/// Variable name and the ID of the service that issues the key.
const KEYS: [(&str, &str); 9] = [
    ("OPENROUTER_API_KEY", "openrouter"),
    ("OPENAI_API_KEY", "openai_api"),
    ("ANTHROPIC_API_KEY", "anthropic"),
    ("GEMINI_API_KEY", "gemini"),
    ("GROQ_API_KEY", "groq"),
    ("MISTRAL_API_KEY", "mistral"),
    ("TOGETHER_API_KEY", "together"),
    ("DEEPSEEK_API_KEY", "deepseek"),
    ("XAI_API_KEY", "xai"),
];

/// Name and address of a service with a fixed destination.
fn service(id: &str) -> Option<(&'static str, &'static str)> {
    match id {
        "openrouter" => Some(("OpenRouter", crate::model_connections::ENDPOINT)),
        "xai" => Some(("xAI", XAI_API_BASE)),
        "deepseek" => Some(("DeepSeek", DEEPSEEK_API_BASE)),
        _ => HOSTED_APIS
            .iter()
            .find(|(known, _, _)| *known == id)
            .map(|(_, name, base)| (*name, *base)),
    }
}

/// The key reference to save for `variable`, when that variable holds a key for `provider`.
pub(in crate::local) fn reference(variable: &str, provider: &str) -> Option<String> {
    KEYS.contains(&(variable, provider)).then(|| format!("{PREFIX}{variable}"))
}

/// Names of known keys that are set, with the service each belongs to. Never a value.
pub(in crate::local) fn found(
    providers: &[SharedProviderRecord],
    is_set: impl Fn(&str) -> bool,
) -> Vec<Value> {
    KEYS.iter()
        .filter(|(variable, _)| is_set(variable))
        .filter_map(|&(variable, id)| {
            let (name, _) = service(id)?;
            Some(json!({
                "name": variable,
                "provider": id,
                "provider_name": name,
                "in_use": providers.iter().any(|p| p.key_variable() == Some(variable)),
            }))
        })
        .collect()
}

pub(in crate::local) fn is_set(variable: &str) -> bool {
    crate::config::load_secret(variable).is_some()
}

/// Accounts whose key variable is no longer set. They stay in the list, marked as not ready.
pub(crate) fn missing_key_ids(
    providers: &[SharedProviderRecord],
) -> std::collections::HashSet<String> {
    providers
        .iter()
        .filter(|p| !p.key_present())
        .map(SharedProviderRecord::connection_id)
        .collect()
}

impl SharedProviderRecord {
    /// The environment variable this account takes its key from. `None` for a saved key, and for
    /// a reference that does not match this account's own service.
    pub(crate) fn key_variable(&self) -> Option<&'static str> {
        let saved = self.vault_slot.strip_prefix(PREFIX)?;
        let (variable, id) = KEYS.iter().find(|(name, _)| *name == saved)?;
        (service(id)?.1 == self.base_url).then_some(*variable)
    }

    /// False only when this account's key variable is not set where Eva runs.
    pub(crate) fn key_present(&self) -> bool {
        self.key_variable().is_none_or(is_set)
    }

    /// What to tell the owner when this account's key variable is not set.
    pub(crate) fn missing_key(&self) -> Option<String> {
        let name = self.key_variable().filter(|name| !is_set(name))?;
        Some(format!("{name} is not set where Eva runs. Set it and restart Eva."))
    }

    /// Whether Eva keeps this account's key in its vault.
    pub(in crate::local) fn key_in_vault(&self) -> bool {
        !self.keyless && !self.eva_local() && self.key_variable().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_key_has_one_fixed_service() {
        let mut names = std::collections::HashSet::new();
        for (variable, id) in KEYS {
            assert!(names.insert(variable), "{variable} is listed twice");
            assert!(service(id).is_some_and(|(_, base)| base.starts_with("https://")), "{id}");
        }
    }

    #[test]
    fn found_keys_carry_names_only_and_mark_the_ones_in_use() {
        let mut account = storage::new_openrouter_sign_in("Demo".into(), "demo/fast".into(), String::new());
        account.vault_slot = reference("OPENROUTER_API_KEY", "openrouter").unwrap();
        let rows = found(&[account], |name| matches!(name, "OPENROUTER_API_KEY" | "GEMINI_API_KEY"));
        assert_eq!(rows, vec![
            json!({"name":"OPENROUTER_API_KEY", "provider":"openrouter", "provider_name":"OpenRouter", "in_use":true}),
            json!({"name":"GEMINI_API_KEY", "provider":"gemini", "provider_name":"Google Gemini", "in_use":false}),
        ]);
    }

    #[test]
    fn a_key_reference_works_only_with_its_own_service() {
        assert!(reference("OPENAI_API_KEY", "groq").is_none());
        assert!(reference("DEMO_PASSWORD", "openai_api").is_none());
        let mut account = storage::new_openrouter_sign_in("Demo".into(), "demo/fast".into(), String::new());
        account.vault_slot = "env:OPENROUTER_API_KEY".into();
        assert!(account.stored_slot_valid());
        for (slot, base) in [
            ("env:OPENROUTER_API_KEY", "https://example.com/v1"),
            ("env:OPENAI_API_KEY", crate::model_connections::ENDPOINT),
            ("env:DEMO_PASSWORD", crate::model_connections::ENDPOINT),
        ] {
            account.vault_slot = slot.into();
            account.base_url = base.into();
            assert!(account.key_variable().is_none() && !account.stored_slot_valid(), "{slot} {base}");
        }
    }
}
