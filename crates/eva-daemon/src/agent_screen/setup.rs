//! On-demand setup for an existing, trusted OpenSSH target. The target,
//! version, archive name and executable location are never supplied by a
//! model. Only an explicit install action contacts the release repository.
use crate::{agent_spaces, db::EvaDb, AppState};
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{io::Read, net::SocketAddr, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type Result<T> = std::result::Result<T, &'static str>;
const VERSION: &str = env!("CARGO_PKG_VERSION");
const INSTALLER: &str = include_str!("../../../../dist-notes/install-screen.sh");
const REPO: &str = "jamesarslan/eva-agent-workspace";
const UNPUBLISHED: &str = "No matching helper has been published yet for this Eva. It comes with the next version. Nothing was changed on that computer.";
const LATER: &str = "GitHub answers no more requests from your network for now. Try again in an hour. Nothing was changed.";
const RELEASE: &str = "Could not verify the matching Eva release on GitHub. Check that this version has been published and try again.";
const SSH: &str =
    "The computer did not answer over SSH, or it refused the sign-in. Open Computers and choose Check now for it.";
const CHECK: &str = "Check the computer again before installing.";
const FAILED: &str = "The remote installation did not finish. Check write access to the helper folder, free disk space, tar and SHA-256 support.";
const PLATFORMS: [&str; 4] = [
    "linux-x86_64",
    "linux-aarch64",
    "macos-x86_64",
    "macos-aarch64",
];

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Check {
        target: String,
    },
    Install {
        target: String,
        platform: String,
        version: String,
        previous: String,
        /// The owner's yes for a helper that Eva did not install. The old file is kept.
        #[serde(default)]
        replace: bool,
        confirmed: bool,
    },
    /// The small browser on a Mac. `get` is the person's yes to its download there.
    Browser {
        target: String,
        #[serde(default)]
        get: bool,
    },
}

struct Info {
    platform: String,
    browser: bool,
    desktop: bool,
    state: String,
    installed: String,
    distribution: String,
    tools: [bool; 9],
    /// What the helper there speaks. 0 when it has no answer.
    language: u32,
}

impl Info {
    fn parse(line: &str) -> Result<Self> {
        let words: Vec<_> = line.split_whitespace().collect();
        let ["eva-screen-v3", platform, browser, desktop, distribution, flags, state, installed, language] =
            words.as_slice()
        else {
            return Err(SSH);
        };
        if !matches!(*distribution, "fedora" | "debian" | "other")
            || flags.len() != 9
            || !flags.bytes().all(|n| matches!(n, b'0' | b'1'))
        {
            return Err(SSH);
        }
        let tools = std::array::from_fn(|i| flags.as_bytes()[i] == b'1');
        if !PLATFORMS.contains(platform)
            || !matches!(*state, "missing" | "installed" | "other")
            || !matches!(*browser, "yes" | "no")
            || !matches!(*desktop, "yes" | "no")
            || (*installed != "none" && (installed.len() > 40 || number(installed).is_none()))
            || (*state == "installed" && *installed == "none")
            || (*state == "missing" && *installed != "none")
        {
            return Err(SSH);
        }
        let language = language.parse().ok().filter(|n| *n < 10_000).ok_or(SSH)?;
        Ok(Self {
            platform: platform.to_string(),
            browser: *browser == "yes",
            desktop: *desktop == "yes",
            state: state.to_string(),
            installed: installed.to_string(),
            distribution: distribution.to_string(),
            tools,
            language,
        })
    }
    /// Whether this Eva and that helper understand each other. The version number does not say it.
    fn fits(&self) -> bool {
        self.state != "missing" && self.language == super::LANGUAGE
    }
    fn view(&self) -> Value {
        let mut missing = Vec::new();
        if self.platform.starts_with("linux-") {
            for (i, key) in ["Xvfb", "xauth", "dbus-run-session"]
                .into_iter()
                .enumerate()
            {
                if !self.tools[i] {
                    missing.push(key);
                }
            }
            if !self.tools[3] && !self.tools[4] {
                missing.push("Xfwm4 or Openbox");
            }
        }
        let can = |replace| eligible(self, &self.platform, VERSION, &self.installed, replace);
        json!({"installable":can(false),"replaceable":can(true),"fits":self.fits(),"platform":self.platform,"browser":self.browser,"desktop":self.desktop,
            "missing":missing,"distribution":self.distribution,"files":self.tools[5],"terminal":self.tools[6],
            "helper_writable":self.tools[7],"profile_writable":self.tools[8],
            "state":self.state,"installed":self.installed,"version":VERSION})
    }
}

fn asset(data: &Value, name: &str, version: &str) -> Result<(String, String, usize)> {
    let tag = format!("v{version}");
    if data["tag_name"] != tag || data["draft"] != false || data["prerelease"] != false {
        return Err(RELEASE);
    }
    let rows = data["assets"].as_array().ok_or(RELEASE)?;
    let mut matched = rows.iter().filter(|v| v["name"] == name);
    // Published, but without a helper for this kind of computer.
    let row = matched.next().ok_or(UNPUBLISHED)?;
    let url = format!("https://github.com/{REPO}/releases/download/{tag}/{name}");
    if matched.next().is_some() || row["state"] != "uploaded" || row["browser_download_url"] != url
    {
        return Err(RELEASE);
    }
    let digest = row["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|d| {
            d.len() == 64
                && d.bytes()
                    .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        })
        .ok_or(RELEASE)?;
    let size = row["size"]
        .as_u64()
        .filter(|n| (1024..=160 * 1024 * 1024).contains(n))
        .ok_or(RELEASE)?;
    Ok((url, digest.into(), size as usize))
}

trait Download {
    fn read(&self, url: &str, limit: usize, archive: bool) -> Result<Vec<u8>>;
}
struct Public;
impl Download for Public {
    fn read(&self, url: &str, limit: usize, archive: bool) -> Result<Vec<u8>> {
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(8))
            .timeout(Duration::from_secs(100))
            .build();
        let get = |url: &str| {
            let answer = agent
                .get(url)
                .set("User-Agent", "Eva-Screen-Setup")
                .set("Accept-Encoding", "identity")
                .call();
            answer.map_err(|e| match e {
                ureq::Error::Status(404, _) => UNPUBLISHED,
                // GitHub answers a limited number of requests an hour from one address.
                ureq::Error::Status(403 | 429, _) => LATER,
                _ => RELEASE,
            })
        };
        let mut response = get(url)?;
        if archive && matches!(response.status(), 301 | 302 | 303 | 307 | 308) {
            let next = url::Url::parse(response.header("Location").ok_or(RELEASE)?)
                .map_err(|_| RELEASE)?;
            if next.scheme() != "https"
                || next.port().is_some()
                || !next.username().is_empty()
                || next.password().is_some()
                || !matches!(
                    next.host_str(),
                    Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
                )
            {
                return Err(RELEASE);
            }
            response = get(next.as_str())?;
        }
        if response.status() != 200 {
            return Err(RELEASE);
        }
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| RELEASE)?;
        if bytes.len() > limit {
            return Err(RELEASE);
        }
        Ok(bytes)
    }
}

fn release(source: &impl Download, platform: &str, version: &str) -> Result<(String, Vec<u8>)> {
    if !PLATFORMS.contains(&platform)
        || version.is_empty()
        || !version.bytes().all(|c| c.is_ascii_digit() || c == b'.')
    {
        return Err(RELEASE);
    }
    let api = format!("https://api.github.com/repos/{REPO}/releases/tags/v{version}");
    let metadata: Value =
        serde_json::from_slice(&source.read(&api, 2 * 1024 * 1024, false)?).map_err(|_| RELEASE)?;
    let name = format!("eva-{version}-{platform}.tar.gz");
    let (url, expected, size) = asset(&metadata, &name, version)?;
    let bytes = source.read(&url, size, true)?;
    if bytes.len() != size || format!("{:x}", Sha256::digest(&bytes)) != expected {
        return Err(RELEASE);
    }
    Ok((expected, bytes))
}

fn number(version: &str) -> Option<[u32; 3]> {
    let parts = version
        .split('.')
        .map(|s| s.parse::<u32>().ok())
        .collect::<Option<Vec<_>>>()?;
    let nums: [u32; 3] = parts.try_into().ok()?;
    (format!("{}.{}.{}", nums[0], nums[1], nums[2]) == version).then_some(nums)
}

fn eligible(info: &Info, platform: &str, version: &str, previous: &str, replace: bool) -> bool {
    version == VERSION
        && info.platform == platform
        && info.installed == previous
        && match info.state.as_str() {
            "missing" => !replace,
            "installed" => !replace && number(previous).is_some_and(|n| Some(n) < number(version)),
            // Somebody else put it there. That needs a yes of its own.
            _ => replace,
        }
}

struct Install {
    platform: String,
    digest: String,
    bytes: Vec<u8>,
    previous: String,
    replace: bool,
}

fn script(input: Option<&Install>) -> Result<String> {
    let source = INSTALLER.replace("\r\n", "\n").replace('\'', "'\\''");
    let args = match input {
        None => "check".to_owned(),
        Some(Install {
            platform,
            digest,
            previous,
            replace,
            ..
        }) => {
            if !PLATFORMS.contains(&platform.as_str())
                || number(VERSION).is_none()
                || (previous != "none" && number(previous).is_none())
                || digest.len() != 64
                || !digest
                    .bytes()
                    .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
            {
                return Err(CHECK);
            }
            let way = if *replace { "replace" } else { "keep" };
            format!("install {platform} {VERSION} {digest} {previous} {way} {}", super::LANGUAGE)
        }
    };
    Ok(format!("/bin/sh -c '{source}' eva-screen {args}"))
}

async fn run(db: &EvaDb, target: &str, input: Option<Install>) -> Result<Info> {
    let mut cmd = tokio::process::Command::from(
        super::controller::remote_command(db, target).map_err(|_| SSH)?,
    );
    let secs = if input.is_some() { 150 } else { 18 };
    let mut child = cmd
        .kill_on_drop(true)
        .arg(script(input.as_ref())?)
        .spawn()
        .map_err(|_| SSH)?;
    tokio::time::timeout(Duration::from_secs(secs),async {
        let written=if let Some(install)=input{
            let mut stdin=child.stdin.take().ok_or(SSH)?;
            stdin.write_all(&install.bytes).await.is_ok()
        }else{
            drop(child.stdin.take());true
        };
        let mut line=String::new();
        child.stdout.take().ok_or(SSH)?.take(512).read_to_string(&mut line).await.map_err(|_|SSH)?;
        if line.len()>=512{return Err(SSH);}
        let status=child.wait().await.map_err(|_|SSH)?;
        match status.code(){
            Some(0) if written =>Info::parse(&line),
            Some(21)=>Err("Screen helpers support Linux and macOS on Intel, AMD and Apple or Arm processors."),
            Some(22)=>Err("The screen helper path is linked or belongs to another installation. Check the folder on that computer."),
            Some(23)=>Err(CHECK),
            Some(26)=>Err(UNPUBLISHED),
            Some(24)=>Err("The transferred file did not match the release checksum. No helper was installed."),
            Some(255)|None=>Err(SSH),
            _=>Err(FAILED)
        }
    }).await.map_err(|_|SSH)?
}

fn small_browser_script(get: bool) -> String {
    let get = if get { " get" } else { "" };
    format!(r#"exec env EVA_HOME="$HOME/.local/share/eva-screens" "$HOME/.local/lib/eva/screen/eva-d" small-browser{get}"#)
}

/// What the helper there says about its small browser. Null from a helper that knows none.
async fn small_browser(db: &EvaDb, target: &str, get: bool) -> Result<Value> {
    let mut cmd = tokio::process::Command::from(
        super::controller::remote_command(db, target).map_err(|_| SSH)?,
    );
    let secs = if get { 900 } else { 18 };
    let child = cmd.kill_on_drop(true).stdin(std::process::Stdio::null()).arg(small_browser_script(get)).spawn().map_err(|_| SSH)?;
    let done = tokio::time::timeout(Duration::from_secs(secs), child.wait_with_output())
        .await
        .map_err(|_| SSH)?
        .map_err(|_| SSH)?;
    match done.status.code() {
        Some(0) if done.stdout.len() < 4096 => serde_json::from_slice(&done.stdout).map_err(|_| SSH),
        Some(255) | None => Err(SSH),
        _ => Ok(Value::Null),
    }
}

async fn setup(db: &EvaDb, actor: &str, action: Action) -> Result<Value> {
    static WRITER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    match action {
        Action::Check { target } => Ok(run(db, &target, None).await?.view()),
        Action::Browser { target, get } => {
            if get {
                db.append_audit(actor, "small_browser", "download on a screen computer");
            }
            small_browser(db, &target, get).await
        }
        Action::Install {
            target,
            platform,
            version,
            previous,
            replace,
            confirmed,
        } => {
            if !confirmed {
                return Err(CHECK);
            }
            let _guard = WRITER.try_lock().map_err(|_| {
                "Another helper installation is already running. Check again in a moment."
            })?;
            let old = run(db, &target, None).await?;
            if !eligible(&old, &platform, &version, &previous, replace) {
                return Err(CHECK);
            }
            let (digest, bytes) =
                tokio::task::spawn_blocking(move || release(&Public, &platform, &version))
                    .await
                    .map_err(|_| RELEASE)??;
            let info = run(
                db,
                &target,
                Some(Install {
                    platform: old.platform.clone(),
                    digest,
                    bytes,
                    previous,
                    replace,
                }),
            )
            .await?;
            if info.state != "installed"
                || info.installed != VERSION
                || info.platform != old.platform
                || !info.fits()
            {
                return Err(FAILED);
            }
            db.append_audit(actor, "install_screen_helper", if replace {
                "Installed matching release. The helper that was there is kept as eva-d.old"
            } else {
                "Installed matching release"
            });
            Ok(info.view())
        }
    }
}

pub(crate) async fn handle(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: std::result::Result<Json<Action>, JsonRejection>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !agent_spaces::same_desktop(peer, &headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"Open Eva directly on the computer running it to set up a screen."}),
            ),
        )
            .into_response();
    }
    let Ok(Json(body)) = body else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":CHECK}))).into_response();
    };
    match setup(&st.db, &actor, body).await {
        Ok(answer) => Json(answer).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, Json(json!({"error":msg}))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Source {
        metadata: Value,
        data: Vec<u8>,
    }
    impl Download for Source {
        fn read(&self, url: &str, limit: usize, archive: bool) -> Result<Vec<u8>> {
            assert!(url.starts_with("https://"));
            if archive {
                assert!(url.starts_with("https://github.com/"));
                assert!(limit <= 160 * 1024 * 1024);
                Ok(self.data.clone())
            } else {
                assert!(url.starts_with("https://api.github.com/"));
                Ok(self.metadata.to_string().into_bytes())
            }
        }
    }
    #[test]
    fn only_a_single_matching_published_asset_can_be_installed() {
        let data = vec![42u8; 1024];
        let name = format!("eva-{VERSION}-linux-x86_64.tar.gz");
        let row = json!({"name":name,"state":"uploaded","size":data.len(),
            "browser_download_url":format!("https://github.com/{REPO}/releases/download/v{VERSION}/{name}"),
            "digest":format!("sha256:{:x}",Sha256::digest(&data))});
        let metadata = json!({"tag_name":format!("v{VERSION}"),"draft":false,"prerelease":false,"assets":[row]});
        let mut fake = Source { metadata, data };
        let get = |f: &Source| release(f, "linux-x86_64", VERSION);
        assert_eq!(get(&fake).unwrap().1, fake.data);
        fake.data[0] = 0;
        assert!(get(&fake).is_err());
        fake.data[0] = 42;
        for (key, bad) in [
            ("digest", json!("sha256:no")),
            ("size", json!(1025)),
            ("state", json!("open")),
            ("browser_download_url", json!("https://example.com/archive")),
        ] {
            fake.metadata["assets"][0][key] = bad;
            assert!(get(&fake).is_err());
            fake.metadata["assets"][0] = row.clone();
        }
        fake.metadata["assets"] = json!([row, row]);
        assert!(get(&fake).is_err());
        fake.metadata["assets"] = json!([row]);
        fake.metadata["draft"] = json!(true);
        assert!(get(&fake).is_err());
    }
    #[test]
    fn check_requires_exact_platform_version_and_unmodified_state() {
        let info =
            Info::parse("eva-screen-v3 linux-aarch64 yes yes fedora 111101111 missing none 0\n")
                .unwrap();
        assert_eq!(info.view()["missing"], json!([]));
        assert_eq!(info.view()["profile_writable"], true);
        let missing =
            Info::parse("eva-screen-v3 linux-x86_64 yes no debian 100010001 missing none 0").unwrap();
        assert_eq!(
            missing.view()["missing"],
            json!(["xauth", "dbus-run-session"])
        );
        assert_eq!(missing.view()["helper_writable"], false);
        assert!(
            Info::parse("eva-screen-v3 linux-x86_64 yes no debian 100010002 missing none 0").is_err()
        );
        assert!(eligible(&info, "linux-aarch64", VERSION, "none", false));
        assert!(!eligible(&info, "linux-aarch64", VERSION, "1.0.0", false));
        assert!(!eligible(&info, "linux-x86_64", VERSION, "none", false));
        assert!(Info::parse("eva-screen-v1 unknown yes yes missing none").is_err());
        assert!(Info::parse("eva-screen-v1 linux-x86_64 yes yes installed 1.0.0 hi").is_err());
        let newer =
            Info::parse("eva-screen-v3 macos-aarch64 yes no other 000000011 installed 999.1.1 9")
                .unwrap();
        assert!(!eligible(&newer, "macos-aarch64", VERSION, "999.1.1", false));
        assert!(Info::parse("eva-screen-v1 macos-aarch64 yes no installed .").is_err());
        let mut req = Install {
            platform: info.platform,
            digest: "a".repeat(64),
            bytes: vec![],
            previous: "none".into(),
            replace: false,
        };
        assert!(script(Some(&req)).unwrap().ends_with(&format!(" none keep {}", super::super::LANGUAGE)));
        req.previous = "1.2.3;exit".into();
        assert!(script(Some(&req)).is_err());
        assert!(serde_json::from_value::<Action>(
            json!({"op":"check","target":"demo","shell":"x"})
        )
        .is_err());
    }

    #[test]
    fn a_helper_that_eva_did_not_install_needs_its_own_yes() {
        let found = |state: &str, version: &str, language: u32| {
            Info::parse(&format!("eva-screen-v3 linux-x86_64 yes yes fedora 111111111 {state} {version} {language}")).unwrap()
        };
        let ours = super::super::LANGUAGE;
        let hand = found("other", VERSION, 0);
        let view = hand.view();
        assert_eq!((&view["installable"], &view["replaceable"], &view["fits"]), (&json!(false), &json!(true), &json!(false)));
        assert!(!eligible(&hand, "linux-x86_64", VERSION, VERSION, false));
        assert!(eligible(&hand, "linux-x86_64", VERSION, VERSION, true));
        assert!(!eligible(&hand, "linux-x86_64", VERSION, "none", true), "it changed meanwhile");
        // The yes for that is no yes for anything else.
        assert!(!eligible(&found("missing", "none", 0), "linux-x86_64", VERSION, "none", true));
        assert!(!eligible(&found("installed", "0.0.1", 0), "linux-x86_64", VERSION, "0.0.1", true));
        // One that was put there by hand and speaks the same is fine as it is.
        assert_eq!(found("other", "none", ours).view()["fits"], true);
        // The same version number is not enough.
        let same = found("installed", VERSION, 0).view();
        assert_eq!((&same["fits"], &same["installable"], &same["replaceable"]), (&json!(false), &json!(false), &json!(false)));
        assert!(Info::parse("eva-screen-v3 linux-x86_64 yes yes fedora 111111111 installed none 1").is_err());
        assert!(Info::parse("eva-screen-v3 linux-x86_64 yes yes fedora 111111111 other none x").is_err());
        assert!(serde_json::from_value::<Action>(json!({"op":"install","target":"demo","platform":"linux-x86_64",
            "version":VERSION,"previous":"none","confirmed":true})).is_ok(), "replace is off unless it is asked for");
    }

    #[cfg(unix)]
    #[test]
    fn a_screen_computer_gets_the_small_browser_itself_and_only_after_a_yes() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".local/lib/eva/screen");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("eva-d"), "#!/bin/sh\necho \"$EVA_HOME $*\"\n").unwrap();
        std::fs::set_permissions(dir.join("eva-d"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let run = |get| {
            let done = std::process::Command::new("/bin/sh").arg("-c").arg(small_browser_script(get))
                .env_clear().env("HOME", home.path()).env("PATH", "/usr/bin:/bin").output().unwrap();
            String::from_utf8(done.stdout).unwrap().trim().to_owned()
        };
        let folder = home.path().join(".local/share/eva-screens");
        assert_eq!(run(false), format!("{} small-browser", folder.display()));
        assert_eq!(run(true), format!("{} small-browser get", folder.display()));
        let looks = serde_json::from_value::<Action>(json!({"op":"browser","target":"demo"})).unwrap();
        assert!(matches!(looks, Action::Browser { get: false, .. }));
    }

    /// The script itself, against folders on this computer, with a small program as the helper.
    #[cfg(unix)]
    #[test]
    fn the_old_helper_is_kept_and_one_that_does_not_fit_never_replaces_it() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::{Command, Stdio};
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".local/lib/eva/screen");
        let run = |install: Option<&Install>| {
            let mut child = Command::new("/bin/sh").arg("-c").arg(script(install).unwrap())
                .env_clear().env("HOME", home.path())
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
            let mut input = child.stdin.take().unwrap();
            // The script may end before it has read everything.
            let _ = std::io::Write::write_all(&mut input, install.map_or(&[][..], |i| &i.bytes));
            drop(input);
            let done = child.wait_with_output().unwrap();
            (done.status.code().unwrap(), String::from_utf8(done.stdout).unwrap())
        };
        let helper = |note: &str, language: u32| format!(
            "#!/bin/sh\n# {note}\ncase \"$1\" in --version) echo 'eva-d {VERSION}';;\n\
             screen-host) read -r line; [ {language} -gt 0 ] && echo '{{\"language\":{language}}}' || echo '{{\"error\":\"request\",\"ok\":false}}';;\n\
             *) touch \"$HOME/started\";; esac\n");
        let put = |name: &str, text: &str| {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(name), text).unwrap();
            std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o700)).unwrap();
        };
        let (code, line) = run(None);
        assert_eq!(code, 0);
        let platform = Info::parse(&line).unwrap().platform;
        assert!(!home.path().join(".local").exists(), "a check writes nothing");
        // A release archive with this helper inside.
        let release = |language: u32| {
            let made = tempfile::tempdir().unwrap();
            let top = format!("eva-{VERSION}-{platform}");
            std::fs::create_dir_all(made.path().join(&top).join("bin")).unwrap();
            for (name, text) in [("bin/eva-d", helper("published", language)), ("LICENSE", "x".into()),
                ("THIRD-PARTY-NOTICES.txt", "x".into()), ("VERSION", VERSION.into())] {
                std::fs::write(made.path().join(&top).join(name), text).unwrap();
            }
            let bytes = Command::new("tar").args(["-czf", "-", "-C"]).arg(made.path()).arg(&top).output().unwrap().stdout;
            Install { platform: platform.clone(), digest: format!("{:x}", Sha256::digest(&bytes)), bytes, previous: VERSION.into(), replace: true }
        };
        let ours = super::super::LANGUAGE;
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();

        // Put there by hand, with the same version number and an older language.
        put("eva-d", &helper("by hand", 0));
        let info = Info::parse(&run(None).1).unwrap();
        assert_eq!((info.state.as_str(), info.installed.as_str(), info.language, info.fits()), ("other", VERSION, 0, false));
        // Without the yes nothing happens, and neither with a published helper that does not fit.
        assert_eq!(run(Some(&Install { replace: false, ..release(ours) })).0, 23);
        assert_eq!(run(Some(&release(0))).0, 26);
        assert!(read("eva-d").contains("by hand") && !dir.join("eva-d.old").exists());

        let (code, line) = run(Some(&release(ours)));
        assert_eq!(code, 0);
        let info = Info::parse(&line).unwrap();
        assert!(info.state == "installed" && info.fits());
        assert!(read("eva-d").contains("published") && read("eva-d.old").contains("by hand"));
        assert!(Info::parse(&run(None).1).unwrap().fits());

        // A second change by hand: the first copy stays too.
        put("eva-d", &helper("again", 0));
        assert_eq!(run(Some(&release(ours))).0, 0);
        assert!(read("eva-d.old").contains("by hand") && read("eva-d.old-2").contains("again"));

        // Links are still refused.
        std::fs::remove_file(dir.join("eva-d")).unwrap();
        std::os::unix::fs::symlink(dir.join("eva-d.old"), dir.join("eva-d")).unwrap();
        assert_eq!((run(None).0, run(Some(&release(ours))).0), (22, 22));
        assert!(!home.path().join("started").exists());
    }
}
