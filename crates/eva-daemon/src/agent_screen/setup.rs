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
const RELEASE: &str = "Could not verify the matching Eva release on GitHub. Check that this version has been published and try again.";
const SSH: &str =
    "The computer did not answer over SSH. Check its address and pair it in Machines.";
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
        confirmed: bool,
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
}

impl Info {
    fn parse(line: &str) -> Result<Self> {
        let words: Vec<_> = line.split_whitespace().collect();
        let ["eva-screen-v2", platform, browser, desktop, distribution, flags, state, installed] =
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
            || ((*state == "installed") != (*installed != "none"))
        {
            return Err(SSH);
        }
        Ok(Self {
            platform: platform.to_string(),
            browser: *browser == "yes",
            desktop: *desktop == "yes",
            state: state.to_string(),
            installed: installed.to_string(),
            distribution: distribution.to_string(),
            tools,
        })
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
        json!({"installable":eligible(self,&self.platform,VERSION,&self.installed),"platform":self.platform,"browser":self.browser,"desktop":self.desktop,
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
    let row = matched.next().ok_or(RELEASE)?;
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
            agent
                .get(url)
                .set("User-Agent", "Eva-Screen-Setup")
                .set("Accept-Encoding", "identity")
                .call()
                .map_err(|_| RELEASE)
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

fn eligible(info: &Info, platform: &str, version: &str, previous: &str) -> bool {
    version == VERSION
        && info.platform == platform
        && info.installed == previous
        && (info.state == "missing"
            || (info.state == "installed"
                && number(previous).is_some_and(|n| Some(n) < number(version))))
}

struct Install {
    platform: String,
    digest: String,
    bytes: Vec<u8>,
    previous: String,
}

fn script(input: Option<&Install>) -> Result<String> {
    let source = INSTALLER.replace("\r\n", "\n").replace('\'', "'\\''");
    let args = match input {
        None => "check".to_owned(),
        Some(Install {
            platform,
            digest,
            previous,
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
            format!("install {platform} {VERSION} {digest} {previous}")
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
            Some(24)=>Err("The transferred file did not match the release checksum. No helper was installed."),
            Some(255)|None=>Err(SSH),
            _=>Err(FAILED)
        }
    }).await.map_err(|_|SSH)?
}

async fn setup(db: &EvaDb, actor: &str, action: Action) -> Result<Info> {
    static WRITER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    match action {
        Action::Check { target } => run(db, &target, None).await,
        Action::Install {
            target,
            platform,
            version,
            previous,
            confirmed,
        } => {
            if !confirmed {
                return Err(CHECK);
            }
            let _guard = WRITER.try_lock().map_err(|_| {
                "Another helper installation is already running. Check again in a moment."
            })?;
            let old = run(db, &target, None).await?;
            if !eligible(&old, &platform, &version, &previous) {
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
                }),
            )
            .await?;
            if info.state != "installed"
                || info.installed != VERSION
                || info.platform != old.platform
            {
                return Err(FAILED);
            }
            db.append_audit(actor, "install_screen_helper", "Installed matching release");
            Ok(info)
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
        Ok(info) => Json(info.view()).into_response(),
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
            Info::parse("eva-screen-v2 linux-aarch64 yes yes fedora 111101111 missing none\n")
                .unwrap();
        assert_eq!(info.view()["missing"], json!([]));
        assert_eq!(info.view()["profile_writable"], true);
        let missing =
            Info::parse("eva-screen-v2 linux-x86_64 yes no debian 100010001 missing none").unwrap();
        assert_eq!(
            missing.view()["missing"],
            json!(["xauth", "dbus-run-session"])
        );
        assert_eq!(missing.view()["helper_writable"], false);
        assert!(
            Info::parse("eva-screen-v2 linux-x86_64 yes no debian 100010002 missing none").is_err()
        );
        assert!(eligible(&info, "linux-aarch64", VERSION, "none"));
        assert!(!eligible(&info, "linux-aarch64", VERSION, "1.0.0"));
        assert!(!eligible(&info, "linux-x86_64", VERSION, "none"));
        assert!(Info::parse("eva-screen-v1 unknown yes yes missing none").is_err());
        assert!(Info::parse("eva-screen-v1 linux-x86_64 yes yes installed 1.0.0 hi").is_err());
        let newer =
            Info::parse("eva-screen-v2 macos-aarch64 yes no other 000000011 installed 999.1.1")
                .unwrap();
        assert!(!eligible(&newer, "macos-aarch64", VERSION, "999.1.1"));
        assert!(Info::parse("eva-screen-v1 macos-aarch64 yes no installed .").is_err());
        let mut req = Install {
            platform: info.platform,
            digest: "a".repeat(64),
            bytes: vec![],
            previous: "none".into(),
        };
        assert!(script(Some(&req)).unwrap().ends_with(" none"));
        req.previous = "1.2.3;exit".into();
        assert!(script(Some(&req)).is_err());
        assert!(serde_json::from_value::<Action>(
            json!({"op":"check","target":"demo","shell":"x"})
        )
        .is_err());
    }
}
