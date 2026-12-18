//! One page read through the private Firecrawl Local binary. The upstream
//! MCP, login, init, crawl and cloud search commands are never available.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use url::{Host, Url};

pub const READ: &str = "firecrawl_read_page";
const BAD_URL: &str = "Provide one public HTTP or HTTPS page URL without credentials.";
const FAILED: &str = "Firecrawl Local could not read this public page. Check the URL, page size and connection. The site may block automated requests.";
const MAX_CHARS: usize = 16_000;

pub struct Reader(PathBuf);

impl Reader {
    pub fn open(home: &Path) -> Result<Self, &'static str> {
        let exe = crate::adapter::firecrawl_program(home)
            .ok_or("Install Firecrawl Local from Plugins on the computer running Eva.")?;
        // A probe never visits a page, but must detect a broken executable.
        if !version_matches(&exe, private_work()?.path()) {
            return Err("Repair the Firecrawl Local installation in Plugins.");
        }
        Ok(Self(exe))
    }

    pub fn read(&self, name: &str, args: &Value) -> Result<Value, &'static str> {
        let url = page(name, args)?;
        let dir = private_work()?;
        let cmd = scrape(&self.0, dir.path(), &url);
        let deadline = Instant::now() + Duration::from_secs(20);
        let reply = crate::vendor_cli::read_json(cmd, deadline, 2 * 1024 * 1024).ok_or(FAILED)?;
        excerpt(&reply)
    }
}

fn private_work() -> Result<tempfile::TempDir, &'static str> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("eva-reader-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder.tempdir().map_err(|_| FAILED)
}

pub(crate) fn version_matches(exe: &Path, work: &Path) -> bool {
    let mut cmd = isolated(exe, work);
    cmd.arg("--version");
    let deadline = Instant::now() + Duration::from_secs(5);
    crate::vendor_cli::read_stdout(cmd, deadline, 128)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .is_some_and(|s| s.trim() == format!("firecrawl-local {}", crate::adapter::FIRECRAWL))
}

fn page(name: &str, args: &Value) -> Result<Url, &'static str> {
    if name != READ || !args.as_object().is_some_and(|o| o.len() == 1) {
        return Err(BAD_URL);
    }
    let raw = args["url"].as_str().ok_or(BAD_URL)?;
    if raw.len() > 2048 || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(BAD_URL);
    }
    let mut url = Url::parse(raw).map_err(|_| BAD_URL)?;
    // The pinned program also resolves and checks public addresses on every hop.
    let Some(Host::Domain(host)) = url.host() else {
        return Err(BAD_URL);
    };
    let domain = host.trim_end_matches('.');
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !domain.contains('.')
        || [".local", ".internal", ".localhost", ".localdomain"]
            .iter()
            .any(|s| domain.ends_with(s))
        || url.query_pairs().any(|(k, _)| {
            matches!(
                k.to_ascii_lowercase().as_str(),
                "token"
                    | "access_token"
                    | "signature"
                    | "x-amz-signature"
                    | "api_key"
                    | "apikey"
                    | "password"
            )
        })
    {
        return Err(BAD_URL);
    }
    url.set_fragment(None);
    Ok(url)
}

fn isolated(exe: &Path, work: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.env_clear()
        .current_dir(work)
        .env("HOME", work)
        .env("USERPROFILE", work)
        .env("TMPDIR", work)
        .env("FIRECRAWL_LOCAL_HOME", work)
        .env("FIRECRAWL_CLI_CREDENTIALS", work.join("unused"))
        .env("FIRECRAWL_CLOUD", "off")
        .env("FIRECRAWL_LOCAL_BROWSER", "never")
        .env("TOKIO_WORKER_THREADS", "2")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn scrape(exe: &Path, work: &Path, url: &Url) -> Command {
    let mut cmd = isolated(exe, work);
    cmd.args([
        "scrape",
        "--public-only",
        "--browser",
        "never",
        "--timeout",
        "15000",
        "--format",
        "markdown",
        "--",
        url.as_str(),
    ]);
    cmd
}

fn excerpt(reply: &Value) -> Result<Value, &'static str> {
    let data = &reply["data"];
    let meta = &data["metadata"];
    if reply["success"] != true
        || data["source"] != "local"
        || data["blocked"] == true
        || meta["engine"] != "local-fetch"
        || !meta["statusCode"]
            .as_u64()
            .is_some_and(|n| (200..300).contains(&n))
    {
        return Err(FAILED);
    }
    let markdown = data["markdown"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(FAILED)?;
    let mut chars = markdown
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'));
    let text: String = chars.by_ref().take(MAX_CHARS).collect();
    if text.trim().is_empty() {
        return Err(FAILED);
    }
    let mut out = json!({"markdown":text,"truncated":chars.next().is_some()});
    if data["warning"].is_string() {
        out["warning"] = json!("The page may be incomplete. JavaScript rendering is disabled.");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firecrawl_accepts_only_one_public_url_and_fixed_options() {
        let input = json!({"url":"https://example.com/doc#ignored"});
        assert!(page("firecrawl_search", &input).is_err());
        assert!(page(
            READ,
            &json!({"url":"https://example.com","browser":"always"})
        )
        .is_err());
        for raw in [
            "--help",
            "file:///demo",
            "https://demo@example.com",
            "http://localhost",
            "http://127.0.0.1",
            "http://[::1]",
            "http://test.local",
            "https://example.com:9010/",
            "https://example.com/?token=demo",
            "https://example.com/\n--help",
        ] {
            assert!(page(READ, &json!({"url":raw})).is_err());
        }
        let url = page(READ, &input).unwrap();
        let work = Path::new("temporary");
        let cmd = scrape(Path::new("installed"), work, &url);
        assert_eq!(cmd.get_current_dir(), Some(work));
        assert!(cmd.get_args().eq([
            "scrape",
            "--public-only",
            "--browser",
            "never",
            "--timeout",
            "15000",
            "--format",
            "markdown",
            "--",
            "https://example.com/doc"
        ]));
        let env: std::collections::BTreeMap<_, _> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_str().unwrap(), v.unwrap().to_str().unwrap()))
            .collect();
        assert_eq!(env["FIRECRAWL_CLOUD"], "off");
        assert_eq!(env["HOME"], "temporary");
        assert!(Path::new(env["FIRECRAWL_CLI_CREDENTIALS"]).starts_with(work));
        assert!(!env.contains_key("FIRECRAWL_API_KEY") && !env.contains_key("PATH"));
    }

    #[test]
    fn firecrawl_returns_a_bounded_excerpt_and_rejects_denied_or_cloud_results() {
        let valid = json!({"success":true,"data":{"source":"local","markdown":"Hello",
            "metadata":{"engine":"local-fetch","statusCode":200}}});
        assert_eq!(
            excerpt(&valid).unwrap(),
            json!({"markdown":"Hello","truncated":false})
        );
        for (field, value) in [
            ("/success", json!(false)),
            ("/data/source", json!("firecrawl-cloud")),
            ("/data/metadata/statusCode", json!(403)),
            ("/data/metadata/engine", json!("local-browser")),
            ("/data/markdown", json!(" ")),
        ] {
            let mut denied = valid.clone();
            *denied.pointer_mut(field).unwrap() = value;
            assert!(excerpt(&denied).is_err());
        }
        let mut blocked = valid.clone();
        blocked["data"]["blocked"] = json!(true);
        assert!(excerpt(&blocked).is_err());
        let mut long = valid;
        long["data"]["markdown"] = json!("猫".repeat(MAX_CHARS + 1));
        long["data"]["warning"] = json!("Do not echo this warning");
        let result = excerpt(&long).unwrap();
        assert_eq!(
            result["markdown"].as_str().unwrap().chars().count(),
            MAX_CHARS
        );
        assert_eq!(result["truncated"], true);
        assert!(!result.to_string().contains("Do not echo"));
    }
}
