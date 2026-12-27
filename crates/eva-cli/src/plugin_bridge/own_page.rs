//! A page that this run itself serves on this computer, in Eva's own browser without sign-ins. To
//! try it counts like a check in the project: a script there could do the same without a browser.
//! A page of anybody else asks, wherever the own page leads.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// An empty tab, and what stands there when a page did not open.
const EMPTY: &[&str] = &["about:blank", "chrome-error://chromewebdata/"];

/// What the browser and this computer say at this moment.
pub(super) trait Around {
    /// Whether everything that listens at this port was started by this run.
    fn serves(&self, port: u16) -> bool;
    /// The address of the page in front. A page writes its own title next to it, so there can be
    /// several ways to read it. None when nobody can tell.
    fn page(&self) -> Vec<String>;
    /// Whether the page shows another page inside it, or did since the last look.
    fn has_frames(&self) -> bool;
}

pub(super) fn is_own(url: &str, around: &dyn Around) -> bool {
    let url = url.trim();
    let page = url.strip_prefix("blob:").unwrap_or(url);
    EMPTY.contains(&url) || eva_webtools::port_on_this_computer(page).is_some_and(|port| !eva_approvals::is_port_of_eva(port) && around.serves(port))
}

/// Whether the page in front is one of this run, however its address is read.
fn is_in_front(around: &dyn Around) -> bool {
    let page = around.page();
    !page.is_empty() && page.iter().all(|url| is_own(url, around))
}

/// Whether this call opens or uses a page of this run and does nothing else. `taken` are the
/// pictures that this run took, which it may take again.
pub(super) fn is_tried(tool: &str, input: &Value, folder: &Path, taken: &BTreeSet<PathBuf>, around: &dyn Around) -> bool {
    let url = input.get("url").and_then(Value::as_str).filter(|url| !url.trim().is_empty());
    match tool {
        "browser_navigate" => return url.is_some_and(|url| is_own(url, around) || super::project_files::is_of_project(url, folder)),
        "browser_tabs" => match (input.get("action").and_then(Value::as_str), url) {
            // Eva has not looked into a separate session yet. An empty tab there comes first.
            (Some("new"), Some(_)) if input.get("isolatedContext").is_some_and(|name| !name.is_null()) => return false,
            (Some("new"), Some(url)) => return is_own(url, around) || super::project_files::is_of_project(url, folder),
            (Some("new" | "select" | "close"), None) => {}
            _ => return false,
        },
        "browser_take_screenshot" => {
            if input.get("filename").is_some_and(|name| !name.is_null() && picture(name, folder, taken).is_none()) {
                return false;
            }
        }
        "browser_click" | "browser_type" | "browser_press_sequentially" | "browser_fill_form" | "browser_press_key" | "browser_select_option" | "browser_check"
        | "browser_uncheck" | "browser_hover" | "browser_drag" | "browser_handle_dialog" | "browser_resize" | "browser_navigate_back" | "browser_close" => {}
        _ => return false,
    }
    // A page inside the page can belong to somebody else. A click lands on it also when it was meant
    // for what stands around it, and a key goes wherever the page has put the cursor. A dialog is never
    // from there: Eva's browser opens none for a page inside that has another address.
    let stays_outside = matches!(tool, "browser_tabs" | "browser_close" | "browser_resize" | "browser_navigate_back" | "browser_handle_dialog");
    // The browser would wait until such a page is there.
    let names_one = targets(input).iter().any(|target| target.to_lowercase().contains("frame"));
    !names_one && is_in_front(around) && (stays_outside || !around.has_frames())
}

/// What to say when an address was not opened. A server that finds its port taken ends, and then the
/// page of another program answers there.
pub(super) fn help(url: Option<&Value>) -> &'static str {
    if url.and_then(Value::as_str).is_some_and(|url| eva_webtools::port_on_this_computer(url.trim()).is_some()) {
        return ". No server that a command of this run started holds this port, perhaps another program has it. A page that you serve yourself on a free port opens without a question";
    }
    ""
}

/// Whether this call reads more than the page of this run that is in front: another page can stand
/// inside it, and the answer to a single request can come from anywhere.
pub(super) fn reads_another(tool: &str, allowed: &BTreeSet<String>, around: &dyn Around) -> bool {
    reads(tool) && is_only_tried(&around.page(), allowed, around) && (tool == "browser_network_request" || around.has_frames())
}

fn reads(tool: &str) -> bool {
    tool.starts_with("browser_verify_")
        || ["browser_snapshot", "browser_console_messages", "browser_network_requests", "browser_network_request", "browser_wait_for"].contains(&tool)
}

/// Whether the answer to this call shows what stands on the page.
pub(super) fn shows(tool: &str) -> bool {
    reads(tool) || tool == "browser_take_screenshot"
}

/// Whether a page of this run is in front that nobody said yes to.
pub(super) fn is_only_tried(page: &[String], allowed: &BTreeSet<String>, around: &dyn Around) -> bool {
    page.iter().any(|url| !EMPTY.contains(&url.trim()) && !place(url).is_some_and(|place| allowed.contains(&place)) && is_own(url, around))
}

/// Whether the page where a step ended is one of this run, a public one, or at a place where the
/// person let Eva go.
pub(super) fn may_be_shown(page: &[String], allowed: &BTreeSet<String>, around: &dyn Around) -> bool {
    let may = |url: &String| {
        place(url).is_some_and(|place| allowed.contains(&place)) || is_own(url, around) || eva_webtools::validate_url(url, &[], &eva_webtools::SystemResolver).is_ok()
    };
    !page.is_empty() && page.iter().all(may)
}

/// What the call points at, also in the fields of a form.
fn targets(input: &Value) -> Vec<&str> {
    match input {
        Value::Object(all) => all.iter().flat_map(|(name, value)| match value {
            Value::String(text) if name == "ref" || name.to_lowercase().ends_with("target") => vec![text.as_str()],
            _ => targets(value),
        }).collect(),
        Value::Array(all) => all.iter().flat_map(targets).collect(),
        _ => Vec::new(),
    }
}

/// Where a picture with this name goes, when that is a new file in the project. The browser counts a
/// name from the folder in which Eva was started.
pub(super) fn picture(name: &Value, folder: &Path, taken: &BTreeSet<PathBuf>) -> Option<PathBuf> {
    let path = std::env::current_dir().ok()?.join(name.as_str()?);
    let kind = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(kind.as_str(), "png" | "jpg" | "jpeg" | "webp") || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    let root = folder.canonicalize().ok()?;
    let there = path.ancestors().skip(1).find_map(|above| above.canonicalize().ok().map(|real| (above.to_path_buf(), real)))?;
    let whole = there.1.join(path.strip_prefix(&there.0).ok()?);
    let hidden = whole.strip_prefix(&root).ok()?.components().any(|part| part.as_os_str().to_string_lossy().starts_with('.'));
    (!hidden && (taken.contains(&whole) || whole.symlink_metadata().is_err())).then_some(whole)
}

/// The address of the page in front, from the list of tabs: `- 0: (current) [Title](address)`.
/// Every way to read that line, because a title can look like an address.
pub(super) fn in_front(tabs: &str) -> Vec<String> {
    let rows: Vec<&str> = tabs.lines().filter(|line| {
        line.strip_prefix("- ").and_then(|line| line.split_once(": (current) [")).is_some_and(|(number, _)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
    }).collect();
    let [row] = rows[..] else { return Vec::new() };
    let ends = |rest: &str| rest.rfind(')').map_or_else(String::new, |end| rest[..end].to_string());
    row.match_indices("](").map(|(at, _)| ends(&row[at + 2..])).collect()
}

/// An address as it may be repeated: without what stands behind the path.
pub(super) fn plain(url: &str) -> String {
    let short = url.split(['?', '#']).next().unwrap_or_default();
    eva_approvals::visible_name(&short.chars().take(200).collect::<String>())
}

/// `http://192.0.2.1:8080` of an address, which stands for the place that a person let Eva open.
pub(super) fn place(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    Some(format!("{scheme}://{}", rest.split(['/', '?', '#']).next()?).to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Fake {
        page: &'static [&'static str],
        frames: bool,
    }

    impl Around for Fake {
        fn serves(&self, port: u16) -> bool {
            matches!(port, 3000 | 45987)
        }
        fn page(&self) -> Vec<String> {
            self.page.iter().map(|url| (*url).to_string()).collect()
        }
        fn has_frames(&self) -> bool {
            self.frames
        }
    }

    const OWN: Fake = Fake { page: &["http://localhost:3000/shop?x=1"], frames: false };

    fn tried(tool: &str, input: &Value, around: &Fake) -> bool {
        is_tried(tool, input, Path::new("/nowhere"), &BTreeSet::new(), around)
    }

    #[test]
    fn a_page_of_this_run_opens_and_nobody_elses() {
        let opens = |url: &str| tried("browser_navigate", &json!({ "url": url }), &OWN);
        for own in ["http://localhost:3000/", "http://127.0.0.1:3000/a?b=c", "http://[::1]:3000", "https://localhost:3000/", "about:blank"] {
            assert!(opens(own), "{own}");
        }
        for other in [
            "http://localhost:3001/", "http://localhost/", "http://192.0.2.10:3000/", "http://192.168.1.1/", "http://10.0.0.1:3000/", "http://demo.localhost:3000/",
            "http://localhost.example.com:3000/", "http://localhost:3000@example.com/", "http://user:pass@localhost:3000/", "http://0.0.0.0:3000/", "https://example.com/",
            "file:///etc/passwd", "data:text/html,<p>", "javascript:alert(1)", "view-source:http://localhost:3000/", "", "localhost:3000",
        ] {
            assert!(!opens(other), "{other}");
        }
        assert!(tried("browser_tabs", &json!({ "action": "new", "url": "http://localhost:3000/" }), &OWN));
        assert!(!tried("browser_tabs", &json!({ "action": "new", "url": "http://localhost:3001/" }), &OWN));
        assert!(!tried("browser_tabs", &json!({ "action": "new", "url": "http://localhost:3000/", "isolatedContext": "second" }), &OWN));
        assert!(tried("browser_tabs", &json!({ "action": "new", "isolatedContext": "second" }), &OWN));
    }

    #[test]
    fn a_page_at_the_address_of_eva_asks_even_when_it_seems_to_be_ones_own() {
        // The port of a running Eva is kept for the whole program, so no other test here uses it.
        assert!(is_own("http://localhost:45987/", &OWN));
        eva_approvals::serving(45987);
        assert!(!is_own("http://localhost:45987/", &OWN) && !is_own("http://127.0.0.1:45987/#/chat", &OWN));
        assert!(!tried("browser_click", &json!({ "target": "e1" }), &Fake { page: &["http://localhost:45987/"], frames: false }));
    }

    #[test]
    fn a_step_on_the_page_counts_only_while_the_page_of_this_run_is_in_front() {
        let steps = [
            ("browser_click", json!({ "target": "e5" })), ("browser_type", json!({ "target": "#name", "text": "Ada" })), ("browser_press_key", json!({ "key": "Enter" })),
            ("browser_fill_form", json!({ "fields": [{ "name": "Name", "target": "e4", "value": "Ada" }] })), ("browser_take_screenshot", json!({})),
            ("browser_close", json!({})), ("browser_tabs", json!({ "action": "close" })), ("browser_navigate_back", json!({})),
        ];
        let away: &[&[&str]] = &[&[], &["https://example.com/"], &["http://192.168.1.1/"], &["http://localhost:3001/"], &["http://localhost:3000/", "http://evil.example/"]];
        for (tool, input) in &steps {
            assert!(tried(tool, input, &OWN), "{tool}");
            for page in away {
                assert!(!tried(tool, input, &Fake { page, frames: false }), "{tool} {page:?}");
            }
        }
        // What runs code, sends a file or reads what is kept asks as before.
        for tool in ["browser_evaluate", "browser_run_code_unsafe", "browser_file_upload", "browser_drop", "browser_cookie_list", "browser_mouse_click_xy", "browser_webmcp_call", "browser_new"] {
            assert!(!tried(tool, &json!({}), &OWN), "{tool}");
        }
    }

    #[test]
    fn a_page_inside_the_page_asks() {
        let goes = |tool: &str, input: &Value, frames| tried(tool, input, &Fake { frames, ..OWN });
        // Also around the page inside, and with a key, which names no place at all.
        for (tool, input) in [
            ("browser_click", json!({ "target": "e5" })), ("browser_click", json!({ "target": "#wrap" })), ("browser_click", json!({ "target": "f1e5" })),
            ("browser_press_key", json!({ "key": "Enter" })), ("browser_press_sequentially", json!({ "target": "e5", "text": "a" })), ("browser_type", json!({ "target": "e5", "text": "a" })),
            ("browser_fill_form", json!({ "fields": [{ "target": "e1", "value": "a" }, { "target": "f2e1", "value": "b" }] })), ("browser_select_option", json!({ "target": "e5" })),
            ("browser_check", json!({ "target": "e5" })), ("browser_uncheck", json!({ "target": "e5" })), ("browser_hover", json!({ "target": "e5" })),
            ("browser_drag", json!({ "startTarget": "e5", "endTarget": "e6" })), ("browser_take_screenshot", json!({})),
        ] {
            assert!(goes(tool, &input, false) && !goes(tool, &input, true), "{tool} {input}");
        }
        for target in ["iframe >> button", "page.frameLocator('#pay').getByRole('button')"] {
            assert!(!goes("browser_click", &json!({ "target": target }), false), "{target}");
        }
        for tool in ["browser_handle_dialog", "browser_close", "browser_navigate_back", "browser_resize"] {
            assert!(goes(tool, &json!({}), true), "{tool}");
        }
    }

    #[test]
    fn to_read_a_page_inside_the_page_asks() {
        let nobody = BTreeSet::new();
        let reads = |tool: &str, frames| reads_another(tool, &nobody, &Fake { frames, ..OWN });
        for tool in ["browser_snapshot", "browser_console_messages", "browser_network_requests", "browser_wait_for", "browser_verify_text_visible"] {
            assert!(reads(tool, true) && !reads(tool, false), "{tool}");
        }
        assert!(reads("browser_network_request", false) && !reads("browser_tabs", true) && !reads("browser_navigate", true));
        // A public page, an empty one, and one that the person said yes to are read as before.
        for page in [&["https://example.com/"][..], &["about:blank"], &[]] {
            assert!(!reads_another("browser_snapshot", &nobody, &Fake { page, frames: true }), "{page:?}");
        }
        let allowed = [place(OWN.page[0]).unwrap()].into();
        assert!(!reads_another("browser_snapshot", &allowed, &Fake { frames: true, ..OWN }));
        assert!(shows("browser_snapshot") && shows("browser_take_screenshot") && !shows("browser_click"));
    }

    #[test]
    fn a_page_of_another_program_is_not_opened_and_eva_says_what_helps() {
        assert!(help(Some(&json!("http://localhost:3001/"))).contains("free port"));
        for other in [None, Some(json!("http://192.168.1.1/")), Some(json!("https://example.com/")), Some(json!(7))] {
            assert_eq!(help(other.as_ref()), "");
        }
    }

    #[test]
    fn what_a_page_led_to_is_shown_only_when_it_is_ones_own_public_or_allowed() {
        let shown = |page: &[&str], allowed: &[&str]| {
            let (page, allowed) = (page.iter().map(|url| (*url).to_string()).collect::<Vec<_>>(), allowed.iter().map(|place| (*place).to_string()).collect());
            may_be_shown(&page, &allowed, &OWN)
        };
        for page in ["http://localhost:3000/next", "http://93.184.216.34/", "about:blank", "chrome-error://chromewebdata/"] {
            assert!(shown(&[page], &[]), "{page}");
        }
        for page in ["http://192.168.1.1/", "http://localhost:3001/", "http://169.254.169.254/latest", "file:///etc/hosts"] {
            assert!(!shown(&[page], &[]) && !shown(&["http://localhost:3000/", page], &[]), "{page}");
        }
        assert!(!shown(&[], &[]), "nobody can tell where it is");
        let router = place("http://192.168.1.1/start?x=1").unwrap();
        assert!(shown(&["http://192.168.1.1/other"], &[&router]) && !shown(&["http://192.168.1.1:8080/"], &[&router]) && !shown(&["http://192.168.1.10/"], &[&router]));
        assert_eq!(plain("http://192.168.1.1/a?token=1#b"), "http://192.168.1.1/a");
    }

    #[test]
    fn a_picture_is_a_new_file_in_the_project() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        std::fs::write(root.join("logo.png"), "old").unwrap();
        let at = |name: &str| root.join(name).to_string_lossy().into_owned();
        let goes = |name: &str, taken: &BTreeSet<PathBuf>| picture(&json!(name), &root, taken);
        let none = BTreeSet::new();
        assert_eq!(goes(&at("shots/one.png"), &none), Some(root.join("shots/one.png")));
        for name in [at("logo.png"), at("a.html"), at("a"), at(".git/a.png"), at("../a.png"), "/etc/a.png".into(), at("shots/../../a.png")] {
            assert_eq!(goes(&name, &none), None, "{name}");
        }
        assert!(goes(&at("logo.png"), &BTreeSet::from([root.join("logo.png")])).is_some(), "its own picture may be taken again");
        #[cfg(unix)]
        {
            let other = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(other.path(), root.join("out")).unwrap();
            std::os::unix::fs::symlink(other.path().join("new.png"), root.join("link.png")).unwrap();
            assert_eq!((goes(&at("out/a.png"), &none), goes(&at("link.png"), &none)), (None, None));
        }
    }

    #[test]
    fn a_title_cannot_pass_for_the_address() {
        let front = |tabs: &str| in_front(tabs);
        assert_eq!(front("### Result\n- 0: [Old](https://example.com/)\n- 1: (current) [Shop](http://localhost:3000/a)"), ["http://localhost:3000/a"]);
        assert_eq!(front("- 0: (current) [](about:blank)"), ["about:blank"]);
        assert_eq!(front("- 0: (current) [Shop (1)](http://localhost:3000/a_(b)) [crashed]"), ["http://localhost:3000/a_(b)"]);
        let own = |tabs: &str| { let page = front(tabs); !page.is_empty() && page.iter().all(|url| is_own(url, &OWN)) };
        assert!(own("- 0: (current) [Shop](http://localhost:3000/)"));
        for made_up in [
            "- 0: (current) [x](http://localhost:3000/)](http://192.168.1.1/)",
            "- 0: (current) [x](http://192.168.1.1/#](http://localhost:3000/)",
            "- 0: (current) [x](http://192.168.1.1/)\n- 1: (current) [x](http://localhost:3000/)",
            "- 0: [x](http://localhost:3000/)", "",
        ] {
            assert!(!own(made_up), "{made_up}");
        }
    }
}
