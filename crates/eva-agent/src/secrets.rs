//! Passwords and keys: how they are found, and how they stay out of what a model, the screen and a
//! saved conversation get to see.

mod find;
mod typed;
mod values;
mod vault;

pub use find::{find_secret_spans, lock_ranges, SecretSpan};
pub use typed::find as typed_keys;
pub use values::{any_text, holds_sure_value, kept_values, spans};
pub use vault::{
    without_keys, without_locks, Chosen, ObfuscateResult, SecretDetection, SecretsConfig, SecretsMode, SessionSecretVault,
};

use eva_harness::ToolSecretHook;
use serde_json::Value;
use std::path::PathBuf;

/// Put the values back in place of the locks that the person sent with this message.
pub fn restore_args(vault: &SessionSecretVault, chosen: &impl Chosen, locks: &[String], tool: &str, mut args: Value) -> Value {
    // The setting authorizes the built-in local command runner only.
    // File writes, plugins, memory, and future tools must keep the locks.
    if tool != "run_command" || locks.is_empty() {
        return args;
    }
    let config = chosen.secrets();
    if config.mode == SecretsMode::Off || !config.restore_in_tools {
        return args;
    }
    // Never change a reviewed executable or working directory. Only
    // this turn's explicitly submitted locks can appear in arguments.
    if let Some(arguments) = args.get_mut("args").and_then(Value::as_array_mut) {
        for argument in arguments {
            if let Value::String(text) = argument {
                *text = vault.restore_str(text, locks);
            }
        }
    }
    args
}

/// For a program that keeps no locks: what looks like a key, and what stands in Eva's own store of
/// keys, never comes back from a tool.
pub struct Hidden {
    data: PathBuf,
}

impl Hidden {
    /// `data` is the data folder of Eva.
    pub fn new(data: PathBuf) -> Self {
        Self { data }
    }

    /// Whether a call would carry the real value of a key.
    pub fn in_call(&self, arguments: &Value) -> bool {
        let kept = kept_values(&self.data);
        any_text(arguments, &|text| holds_sure_value(text) || kept.iter().any(|value| text.contains(value.as_str())))
    }
}

impl ToolSecretHook for Hidden {
    fn restore_args(&self, _: &str, args: Value) -> Value {
        args
    }

    fn scrub_output(&self, text: &str) -> String {
        let mut safe = text.to_string();
        for value in kept_values(&self.data) {
            safe = safe.replace(&value, "[REDACTED]");
        }
        without_keys(&safe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tool_never_shows_a_key_and_an_ordinary_text_stays_as_it_is() {
        let home = tempfile::tempdir().unwrap();
        // Put together here, so that no scan takes them for real ones.
        let known = format!("{}{}", "gh".to_string() + "p_", "q7Rk2mVx9TbLz4Wc8NpJs5Hd3FyGa6Xw1Qe2");
        let own = ["quiet", "otter", "walks", "home"].join("-");
        std::fs::write(home.path().join("secrets.env"), format!("DEMO_KEY={own}\n")).unwrap();
        std::fs::create_dir(home.path().join("chatgpt")).unwrap();
        let (access, renewal) = (["made", "up", "access"].join("-"), ["made", "up", "renewal"].join("-"));
        std::fs::write(home.path().join("chatgpt/cg_0123456789ab.json"), json!({"tokens": {"access": access, "renewal": renewal}}).to_string()).unwrap();
        let hidden = Hidden::new(home.path().to_path_buf());
        let plan = hidden.scrub_output(&format!("one {access} two {renewal} three"));
        assert!(!plan.contains(&access) && !plan.contains(&renewal) && plan.ends_with(" three"), "{plan}");
        let shown = hidden.scrub_output(&format!("token {known}\nother {own}\nthe total is 42"));
        assert!(!shown.contains(&known) && !shown.contains(&own) && shown.ends_with("\nthe total is 42"), "{shown}");
        let source = "let api_key = std::env::var(\"DEMO_API_KEY\")?;";
        assert_eq!(hidden.scrub_output(source), source);
        assert!(hidden.in_call(&json!({"args": [known]})) && hidden.in_call(&json!({"args": ["-H", own]})));
        assert!(!hidden.in_call(&json!({"args": ["test", "--locked"]})));
    }
}
