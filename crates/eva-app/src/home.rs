//! Which Eva this app belongs to: her data folder, her address and the sign-in.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use eva_setup::{launchd_plist_path, parse_launchd_plist_target, SetupHost, TOKEN_ENV_KEY, TOKEN_FILE_NAME};
use serde_json::Value;

/// The released app. Any other name is a copy that somebody builds and tries.
pub const APP_ID: &str = "dev.eva.app";

/// `EVA_HOME`, else the folder of the Eva that already starts on this Mac, else the usual one.
/// A copy for tests never falls back to a real data folder.
pub fn data_folder(app_id: &str, eva_home: Option<&OsStr>, host: &dyn SetupHost) -> Result<PathBuf, String> {
    if let Some(dir) = eva_home.filter(|dir| !dir.to_string_lossy().trim().is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    if app_id != APP_ID {
        return Err("This is a test copy of Eva. Start it with EVA_HOME set to the data folder it may use.".into());
    }
    let home = host.home_dir();
    let entry = host.read_to_string(&launchd_plist_path(&home)).ok();
    let known = entry.and_then(|text| parse_launchd_plist_target(&text).data_dir);
    Ok(known.unwrap_or_else(|| home.join(".eva-runtime")))
}

/// Where the Eva of a data folder answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    host: String,
    pub port: u16,
}

impl Address {
    /// From `[server] bind`. An Eva that listens everywhere is reached on this Mac itself.
    pub fn of_bind(bind: &str) -> Option<Self> {
        let (host, port) = bind.trim().rsplit_once(':')?;
        let host = match host {
            "" | "0.0.0.0" => "127.0.0.1",
            "[::]" => "[::1]",
            other => other,
        };
        Some(Self { host: host.into(), port: port.parse().ok().filter(|port| *port != 0)? })
    }

    /// An address that no page has.
    pub fn nowhere() -> Self {
        Self { host: String::new(), port: 0 }
    }

    /// The settings of `data`, or the last ones that worked while the file is broken.
    pub fn of(data: &Path) -> Self {
        let env = eva_doctor::RealEnv::new().at(data.to_path_buf()).with_settings_reader(eva_doctor::settings::ask_eva_d);
        let text = eva_doctor::settings::path_in_use(&env).and_then(|path| std::fs::read_to_string(path).ok());
        let bind = text.and_then(|text| text.parse::<toml::Value>().ok())
            .and_then(|all| all.get("server")?.get("bind")?.as_str().map(str::to_owned));
        bind.and_then(|bind| Self::of_bind(&bind)).unwrap_or(Self { host: "127.0.0.1".into(), port: eva_setup::DEFAULT_BIND_PORT })
    }

    pub fn origin(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    /// The words that the Windows tray uses.
    pub fn short(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// The sign-in of this person, from the file only they can read.
pub fn token(data: &Path) -> Option<String> {
    let text = std::fs::read_to_string(data.join(TOKEN_FILE_NAME)).ok()?;
    text.lines().filter_map(|line| line.trim().split_once('=')).find(|(key, _)| key.trim() == TOKEN_ENV_KEY)
        .map(|(_, value)| value.trim().trim_matches(['"', '\'']).to_owned()).filter(|value| !value.is_empty())
}

/// Sign the page in before it starts, as if the person had typed the token there. The script runs
/// in the main page of exactly this address, so no other page and no frame ever sees it, and
/// nothing of it reaches an address, the history or the disk.
pub fn sign_in_script(address: &Address, token: &str) -> String {
    let quoted = |text: &str| Value::from(text).to_string();
    format!(
        "if(location.origin==={}){{try{{sessionStorage.setItem(\"eva.session.token\",{})}}catch(_){{}}}}",
        quoted(&address.origin()), quoted(token),
    )
}

/// One question to the running Eva. `None` when she does not answer or does not know this sign-in.
pub fn get(address: &Address, token: &str, path: &str) -> Option<Value> {
    let request = ureq::get(&format!("{}{path}", address.origin())).timeout(Duration::from_secs(4));
    request.set("Authorization", &format!("Bearer {token}")).call().ok()?.into_json().ok()
}

/// The version of the Eva that answers at the address, or `None` when none does.
pub fn version_running(address: &Address) -> Option<String> {
    let said: Value = ureq::get(&format!("{}/api/health", address.origin())).timeout(Duration::from_secs(2)).call().ok()?.into_json().ok()?;
    (said["service"] == "eva-d").then(|| said["version"].as_str().unwrap_or_default().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::found::tests::Mac;

    #[test]
    fn a_test_copy_never_opens_a_real_data_folder() {
        let mac = Mac::new();
        assert!(data_folder("dev.eva.apptest", None, &mac).unwrap_err().contains("EVA_HOME"));
        assert!(data_folder("dev.eva.apptest", Some(OsStr::new("  ")), &mac).is_err());
        assert_eq!(data_folder("dev.eva.apptest", Some(OsStr::new("/tmp/one")), &mac).unwrap(), Path::new("/tmp/one"));
        assert_eq!(data_folder(APP_ID, None, &mac).unwrap(), mac.home_dir().join(".eva-runtime"));
    }

    #[test]
    fn an_eva_that_already_starts_here_keeps_her_folder() {
        let mac = Mac::new();
        let entry = eva_setup::render_launchd_plist(Path::new("/home/user/.local/bin/eva-d"), Path::new("/home/user/elsewhere"));
        mac.write_file(&launchd_plist_path(&mac.home_dir()), &entry, false).unwrap();
        assert_eq!(data_folder(APP_ID, None, &mac).unwrap(), Path::new("/home/user/elsewhere"));
    }

    #[test]
    fn addresses_lead_to_this_mac() {
        let origin = |bind| Address::of_bind(bind).map(|a| a.origin());
        assert_eq!(origin("127.0.0.1:4390").as_deref(), Some("http://127.0.0.1:4390"));
        assert_eq!(origin("0.0.0.0:4310").as_deref(), Some("http://127.0.0.1:4310"));
        assert_eq!(origin("[::]:4310").as_deref(), Some("http://[::1]:4310"));
        assert_eq!(origin("192.0.2.10:4310").as_deref(), Some("http://192.0.2.10:4310"));
        assert_eq!((origin("4310"), origin("127.0.0.1:0"), origin("127.0.0.1:x")), (None, None, None));
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Address::of(dir.path()).port, eva_setup::DEFAULT_BIND_PORT);
        std::fs::write(dir.path().join("eva.toml"), "[server]\nbind = \"127.0.0.1:4555\"\n").unwrap();
        assert_eq!(Address::of(dir.path()).port, 4555);
    }

    #[test]
    fn the_sign_in_is_read_quoted_and_bound_to_one_address() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(token(dir.path()), None);
        std::fs::write(dir.path().join("secrets.env"), "# keys\nOTHER=1\nEVA_API_BEARER_TOKEN=\"example-token\"\n").unwrap();
        assert_eq!(token(dir.path()).as_deref(), Some("example-token"));
        let script = sign_in_script(&Address::of_bind("127.0.0.1:4555").unwrap(), "a\"b</script>");
        assert!(script.starts_with("if(location.origin===\"http://127.0.0.1:4555\")"), "{script}");
        assert!(script.contains(r#""a\"b</script>""#), "{script}");
    }
}
