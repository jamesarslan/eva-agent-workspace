//! Keys of Eva herself that stand in her environment. No agent and no command that she starts
//! gets to see them.
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::RwLock;

const RELAY_KEY: &str = "EVA_VERTEX_RELAY_KEY";
/// The names of the variables, and the values that were taken out of the environment.
static OWN: RwLock<BTreeMap<String, Option<String>>> = RwLock::new(BTreeMap::new());

fn own() -> BTreeMap<String, Option<String>> {
    OWN.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// From now on, no command gets the variable `name`.
pub fn keep_from_commands(name: &str) {
    let name = name.trim();
    if !name.is_empty() {
        OWN.write().unwrap_or_else(|e| e.into_inner()).entry(name.to_string()).or_default();
    }
}

/// Take these variables out of the environment of this program, so that nothing it starts can
/// inherit them, whoever starts it. [`own_key`] still knows them. Call once at start-up, before
/// any other thread does work.
pub fn take_own_keys<S: AsRef<str>>(names: impl IntoIterator<Item = S>) {
    let mut own = OWN.write().unwrap_or_else(|e| e.into_inner());
    for name in names.into_iter().map(|name| name.as_ref().trim().to_string()).chain([RELAY_KEY.to_string()]) {
        // A name that no system takes would end the program.
        if name.is_empty() || name.contains(['=', '\0']) {
            continue;
        }
        let kept = own.entry(name.clone()).or_default();
        if let Ok(value) = std::env::var(&name) {
            *kept = Some(value);
            std::env::remove_var(&name);
        }
    }
}

/// What a variable holds, also when it was taken out of the environment.
pub fn own_key(name: &str) -> Option<String> {
    std::env::var(name).ok().or_else(|| own().remove(name.trim()).flatten())
}

/// The values that were taken out of the environment. Short ones would match by chance in a text.
pub fn own_key_values() -> Vec<String> {
    own().into_values().flatten().map(|value| value.trim().to_string()).filter(|value| value.len() >= 12).collect()
}

/// The variables that hold a key of Eva.
pub fn own_key_names() -> Vec<String> {
    let mut names = own();
    names.entry(RELAY_KEY.to_string()).or_default();
    names.into_keys().collect()
}

/// Take Eva's own keys out of the environment of a command. What was given to this one command on
/// purpose stays, such as the key of a connection that the person chose for it.
pub fn without_own_keys(command: &mut Command) -> &mut Command {
    for name in own_key_names() {
        if !command.get_envs().any(|(key, value)| key == name.as_str() && value.is_some()) {
            command.env_remove(name);
        }
    }
    command
}

/// Only for a program that is Eva herself: it needs the keys that this one took.
pub fn with_own_keys(command: &mut Command) -> &mut Command {
    command.envs(own().into_iter().filter_map(|(name, value)| Some((name, value?))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_gets_no_own_key_unless_it_was_given_one() {
        keep_from_commands("EVA_DEMO_OWN_KEY");
        let mut command = Command::new("true");
        without_own_keys(&mut command);
        for name in ["EVA_VERTEX_RELAY_KEY", "EVA_DEMO_OWN_KEY"] {
            assert!(command.get_envs().any(|(k, v)| k == name && v.is_none()), "{name}");
        }
        let mut given = Command::new("true");
        given.env("EVA_DEMO_OWN_KEY", "demo");
        without_own_keys(&mut given);
        assert!(given.get_envs().any(|(k, v)| k == "EVA_DEMO_OWN_KEY" && v.is_some()));
    }

    #[test]
    fn a_taken_key_is_gone_for_every_command_and_only_eva_finds_it() {
        std::env::set_var("EVA_DEMO_TAKEN_KEY", "demo-taken-key-1");
        take_own_keys(["EVA_DEMO_TAKEN_KEY", " ", "NOT=A NAME"]);
        assert!(std::env::var_os("EVA_DEMO_TAKEN_KEY").is_none());
        // A second look does not lose it.
        take_own_keys(["EVA_DEMO_TAKEN_KEY"]);
        assert_eq!(own_key("EVA_DEMO_TAKEN_KEY").as_deref(), Some("demo-taken-key-1"));
        assert!(own_key_values().contains(&"demo-taken-key-1".to_string()));
        let mut eva = Command::new("true");
        with_own_keys(&mut eva);
        assert!(eva.get_envs().any(|(k, v)| k == "EVA_DEMO_TAKEN_KEY" && v == Some("demo-taken-key-1".as_ref())));
    }
}
