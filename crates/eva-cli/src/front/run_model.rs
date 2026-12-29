//! Which model `eva run` takes when nobody names one: the one that the person chose last in the
//! terminal in this folder, as a new conversation does.

use super::last::{self, Last};
use super::models::{self, Chosen};
use crate::harness_cmd::HarnessCommonArgs;
use std::path::Path;

pub(crate) struct RunModel {
    /// The options that reach the chosen model, and nothing else when it does not answer.
    pub(crate) args: HarnessCommonArgs,
    pub(crate) chosen: bool,
    /// The person chose one, and it was taken away since then.
    pub(crate) gone: Option<String>,
    /// A key answers for the Google sign-in that was chosen: another account and another bill.
    pub(crate) by_key: bool,
}

/// An own option or a saved conversation names its model itself.
fn named(args: &HarnessCommonArgs) -> bool {
    args.preset.is_some() || args.continue_session || args.session.is_some() || Chosen::of_args(args).is_some()
}

pub(crate) fn run_model(data: &Path, args: &HarnessCommonArgs) -> RunModel {
    let same = |gone| RunModel { args: args.clone(), chosen: false, gone, by_key: false };
    let Some(folder) = (!named(args)).then(|| super::folder_of(args).ok()).flatten() else { return same(None) };
    let last = Last::of(std::fs::read_to_string(last::file(data)).ok().as_deref());
    let Some(here) = last.here(&folder) else { return same(None) };
    if !here.lane.is_empty() && !models::lanes(data).iter().any(|lane| lane.id == here.lane) {
        return same(Some(here.words()));
    }
    let Some((chosen, by_key)) = models::at_start(data, &folder, &last, args) else { return same(None) };
    RunModel { args: chosen.args(args), chosen: true, gone: None, by_key }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANES: &str = r#"
[[lanes]]
id = "cloud"
kind = "openai"
enabled = true
base_url = "https://api.example.com/v1"
model = "demo-large"

[[lanes]]
id = "home"
kind = "openai"
enabled = true
base_url = "http://192.0.2.10:8080/v1"
model = "demo-32b"
"#;

    fn args(words: &[&str], folder: &Path) -> HarnessCommonArgs {
        HarnessCommonArgs { workspace: Some(folder.into()), ..crate::chat::ChatArgs::of(words).common }
    }

    #[test]
    fn a_run_takes_the_model_chosen_last_in_this_folder_and_an_own_option_wins() {
        let (data, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(data.path().join("eva.toml"), LANES).unwrap();
        let took = |words: &[&str]| run_model(data.path(), &args(words, folder.path()));
        assert!(!took(&[]).chosen, "nobody chose one yet");

        let root = folder.path().canonicalize().unwrap();
        let home = Chosen { lane: "home".into(), effort: "high".into(), ..Chosen::default() };
        last::keep(data.path(), |last| last.chose(&root, &home, 1));
        let run = took(&["--no-web"]);
        assert!(run.chosen && run.args.no_web);
        assert_eq!((run.args.lane.as_deref(), run.args.thinking.as_deref()), (Some("home"), Some("high")));
        assert_eq!(took(&["--thinking", "low"]).args.thinking.as_deref(), Some("low"));

        for own in [&["--lane", "cloud"][..], &["--model", "demo-large"], &["--server", "http://127.0.0.1:9"], &["--continue"], &["--session", "ws_1"]] {
            let run = took(own);
            assert!(!run.chosen && run.gone.is_none(), "{own:?}");
            assert_eq!(run.args.lane.as_deref(), own.contains(&"cloud").then_some("cloud"));
        }

        // The same folder through a link is the same folder.
        #[cfg(unix)]
        {
            let link = data.path().join("link");
            std::os::unix::fs::symlink(folder.path(), &link).unwrap();
            assert!(run_model(data.path(), &args(&[], &link)).chosen);
        }

        last::keep(data.path(), |last| last.chose(&root, &Chosen { lane: "old".into(), name: "Old one".into(), ..Chosen::default() }, 2));
        let run = took(&[]);
        assert_eq!((run.chosen, run.gone.as_deref(), run.args.lane), (false, Some("Old one"), None));
    }
}
