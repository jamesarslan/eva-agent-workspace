//! `eva forget`: delete the chats, settings and saved keys of this agent. The scripts that remove
//! the program call it for `--all`.

use std::fs;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use eva_plugins::{PluginStore, Vault};
use serde::Serialize;

use crate::base::CliVault;
use crate::lanes_cmd::{read_lanes, remove_lane_from_config};
use crate::{confirm_yes_no, default_home_dir, emit_error, eva_data_dir, out_line, plural, print_json};

/// The whole Eva keeps its sign-in token here. Its data is not this program's to delete.
const OF_WHOLE_EVA: &str = "secrets.env";
/// One of these is in every folder that this program has written.
const MARKS: [&str; 7] = ["terminal", eva_turns::plan::sign_in::FOLDER, "work-native", "settings.toml", "eva.toml", "work-level.json", eva_webtools::search::SEARCH_FILE];

#[derive(Args)]
pub(crate) struct ForgetArgs {
    /// Do not ask
    #[arg(long)]
    yes: bool,
}

#[derive(Serialize)]
struct Forgotten {
    data_dir: String,
    deleted: bool,
    /// Keys that the password store of the system did not give up.
    kept_keys: Vec<String>,
}

/// `by_eva` says that a job of Eva started this command.
pub(crate) fn run(args: &ForgetArgs, json: bool, by_eva: bool) -> io::Result<ExitCode> {
    if by_eva {
        return emit_error("Only a person can delete the chats and settings of Eva.", json, 2);
    }
    let data = eva_data_dir();
    let done = |deleted, kept_keys| Forgotten { data_dir: data.to_string_lossy().into_owned(), deleted, kept_keys };
    if !data.exists() {
        return if json { print_json(&done(false, Vec::new())) } else { out_line("There is nothing to delete.").map(|()| ExitCode::SUCCESS) };
    }
    if let Err(why) = may_go(&data, default_home_dir().as_deref()) {
        return emit_error(&why, json, 1);
    }
    let vault = CliVault::open(&data);
    let lanes = match keys_of_lanes(&data) {
        Ok(lanes) => lanes,
        Err(why) => return emit_error(&why, json, 1),
    };
    if !args.yes {
        let what = format!("Delete all chats, settings and saved keys of Eva in {}? This cannot be undone. [y/N]: ", data.display());
        match confirm_yes_no(&what, "delete them", io::stdin().is_terminal(), json, &mut io::stdin().lock()) {
            Ok(true) => {}
            Ok(false) => return emit_error("Nothing was deleted.", json, 1),
            Err(why) => return emit_error(why.message(), json, why.exit_code()),
        }
    }
    crate::chatgpt_cmd::sign_out_of_all(&data);
    let apps = PluginStore::open_default(&data).ok();
    let kept = forget_keys(&data, &lanes, &vault, apps.as_ref());
    if !kept.is_empty() && !json {
        out_line(&format!("The password store kept {}: {}. Delete {} there.", plural(kept.len(), "key", "keys"), kept.join(", "), if kept.len() == 1 { "it" } else { "them" }))?;
    }
    if let Err(why) = fs::remove_dir_all(&data) {
        return emit_error(&format!("{} could not be deleted: {why}", data.display()), json, 1);
    }
    if json {
        return print_json(&done(true, kept));
    }
    out_line(&format!("Deleted {}.", data.display()))?;
    Ok(ExitCode::SUCCESS)
}

/// Whether this folder is the data of this program and of nothing else.
fn may_go(data: &Path, home: Option<&Path>) -> Result<(), String> {
    let at = data.display();
    if data.symlink_metadata().is_ok_and(|kind| kind.file_type().is_symlink()) {
        return Err(format!("{at} is a link. Delete the folder that it leads to yourself."));
    }
    if data.join(OF_WHOLE_EVA).exists() {
        return Err(format!("{at} belongs to the whole Eva. eva setup remove takes it away."));
    }
    let full = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let (inside, around): (PathBuf, Option<PathBuf>) = (full(data), home.map(full));
    let wide = inside.parent().is_none() || around.is_some_and(|home| home.starts_with(&inside));
    if wide || data.join(".git").exists() || !MARKS.iter().any(|mark| data.join(mark).exists()) {
        return Err(format!("{at} does not look like a data folder of Eva. Look at EVA_HOME."));
    }
    Ok(())
}

/// The names of the models with an address or a key of their own.
fn keys_of_lanes(data: &Path) -> Result<Vec<String>, String> {
    let config = data.join("eva.toml");
    if !config.exists() {
        return Ok(Vec::new());
    }
    Ok(read_lanes(&config)?.into_iter().map(|lane| lane.name).collect())
}

/// Take the keys of the models and of the apps out of the password store. Returns those that stayed.
fn forget_keys<V: Vault>(data: &Path, lanes: &[String], vault: &dyn Vault, apps: Option<&PluginStore<V>>) -> Vec<String> {
    let mut kept = Vec::new();
    for lane in lanes {
        if !matches!(remove_lane_from_config(&data.join("eva.toml"), lane, vault), Ok((_, None))) {
            kept.push(lane.clone());
        }
    }
    let Some(store) = apps else { return kept };
    for account in store.list_accounts(None).unwrap_or_default() {
        if !store.delete_account(&account.id).is_ok_and(|done| done.secrets_removed) {
            kept.push(account.label);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lanes_cmd::{add_lane_to_config, AddKeySource};
    use eva_plugins::{MemoryVault, VAULT_SERVICE};

    #[test]
    fn only_a_folder_of_this_program_goes() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        fs::create_dir(&data).unwrap();
        assert!(may_go(&data, Some(home.path())).unwrap_err().contains("does not look like"), "nothing of Eva in it");
        for mark in MARKS {
            fs::write(data.join(mark), "").unwrap();
            assert_eq!(may_go(&data, Some(home.path())), Ok(()), "{mark}");
            fs::remove_file(data.join(mark)).unwrap();
        }
        fs::create_dir(data.join("terminal")).unwrap();
        assert_eq!(may_go(&data, Some(home.path())), Ok(()));
        assert!(may_go(&data, Some(&data)).is_err(), "the home folder");
        assert!(may_go(&data, Some(&data.join("terminal"))).is_err(), "a folder around the home folder");
        fs::create_dir(data.join(".git")).unwrap();
        assert!(may_go(&data, Some(home.path())).is_err(), "a project");
        fs::remove_dir(data.join(".git")).unwrap();
        fs::write(data.join(OF_WHOLE_EVA), "").unwrap();
        assert!(may_go(&data, Some(home.path())).unwrap_err().contains("whole Eva"));
        #[cfg(unix)]
        {
            fs::remove_file(data.join(OF_WHOLE_EVA)).unwrap();
            std::os::unix::fs::symlink(&data, home.path().join("link")).unwrap();
            assert!(may_go(&home.path().join("link"), Some(home.path())).unwrap_err().contains("link"));
        }
    }

    #[test]
    fn the_keys_of_models_leave_the_password_store() {
        let data = tempfile::tempdir().unwrap();
        let config = data.path().join("eva.toml");
        let vault = MemoryVault::new();
        vault.put(VAULT_SERVICE, "lane:demo", "made-up").unwrap();
        add_lane_to_config(&config, "demo", "https://example.com/v1", "m", AddKeySource::Vault("lane:demo")).unwrap();
        let lanes = keys_of_lanes(data.path()).unwrap();
        assert_eq!(lanes, ["demo"]);
        assert!(forget_keys::<MemoryVault>(data.path(), &lanes, &vault, None).is_empty());
        assert_eq!(vault.get(VAULT_SERVICE, "lane:demo").unwrap(), None);
    }
}
