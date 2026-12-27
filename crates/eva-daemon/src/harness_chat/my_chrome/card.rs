//! What an approval card says about one step in the person's own Chrome.
//! They answer as their signed-in self, so the card names the page a step will
//! touch and shows every value in full.
use super::Value;
use eva_plugins::my_chrome::only_reads;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// What a step does, in the words the card shows. Eva offers only these steps.
/// Pictures, recordings and page audits are left out: Eva cannot show what they
/// make, so the person would approve a step that gives nothing.
pub(in crate::harness_chat) fn plain_title(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "list_pages" => "See your open tabs",
        "select_page" => "Choose a tab",
        "take_snapshot" => "Read a page",
        "wait_for" => "Wait for text on a page",
        "list_console_messages" | "get_console_message" => "Read a page's error log",
        "get_css_styles" => "Read a page's styles",
        "click" => "Click",
        "hover" => "Point at something",
        "drag" => "Drag something",
        "fill" | "type_text" => "Type text",
        "fill_form" => "Fill in a form",
        "press_key" => "Press a key",
        "handle_dialog" => "Answer a page's question",
        "upload_file" => "Upload a file",
        "navigate_page" => "Go to another page in a tab",
        "new_page" => "Open a new tab",
        "close_page" => "Close a tab",
        _ => return None,
    })
}

const MAX_TITLE: usize = 50;
const MAX_ITEM: usize = 160;
/// Room for a title and the longest possible site name.
const MAX_TAB: usize = 400;
/// A longer value starts on its own line, after its length.
const LONG_VALUE: usize = 120;
/// The agent chooses numbers and the names of values this version does not know.
const MAX_LABEL: usize = 40;

/// First words of a result after the server lost Chrome. Old tab numbers are void then.
const RECONNECTED: &str = "Note: the browser was restarted or reconnected";
const MOVED: &str = "Page navigated to ";
/// A page chooses the text of a dialog, and it comes before the server's lists.
const DIALOG: &str = "# Open dialog\n";

/// Words the server adds for programs. They stand outside the quoted name.
const JARGON: [&str; 5] = ["disableable", "expandable", "focusable", "focused", "selectable"];
/// Choices about how much comes back. They change nothing on the page.
const READING_OPTIONS: [&str; 6] = ["includeSnapshot", "timeout", "verbose", "visible", "pageSize", "pageIdx"];

type Labels = BTreeMap<String, String>;

/// What the agent has read so far, so a card can name a tab and a button
/// instead of showing only the numbers the server gave them.
#[derive(Default)]
pub(in crate::harness_chat) struct Seen(Mutex<Known>);

#[derive(Default)]
struct Known {
    tabs: Labels,
    /// Kept per tab, so one page can never name a button on another.
    on_page: BTreeMap<u64, Labels>,
}

impl Seen {
    /// Forget everything: another Chrome gives the same numbers to other tabs.
    pub(in crate::harness_chat) fn forget(&self) {
        if let Ok(mut known) = self.0.lock() {
            *known = Known::default();
        }
    }

    /// Whether a step names something on a page that nobody has read in this message.
    pub(in crate::harness_chat) fn unread(&self, arguments: &Value) -> bool {
        let names = ["uid", "from_uid", "to_uid", "elements"].iter().any(|key| !arguments[key].is_null());
        let read = |page: u64| self.0.lock().is_ok_and(|known| known.on_page.contains_key(&page));
        names && !arguments["pageId"].as_u64().is_some_and(read)
    }

    /// Learn names only from the lists the server writes itself. Other results,
    /// such as a page's error log, hold text that the page chose.
    pub(in crate::harness_chat) fn note(&self, tool: &str, arguments: &Value, text: &str, failed: bool) {
        let Ok(mut known) = self.0.lock() else { return };
        let page = arguments["pageId"].as_u64();
        if text.starts_with(RECONNECTED) {
            *known = Known::default();
        }
        // The tab can show another site now. An old name on the next card would
        // be worse than none.
        let moved = failed
            || matches!(tool, "navigate_page" | "handle_dialog")
            || text.lines().any(|line| line.starts_with(MOVED));
        if let Some(page) = page.filter(|_| moved && !only_reads(tool, arguments)) {
            known.tabs.remove(&page.to_string());
            known.on_page.remove(&page);
        }
        if failed {
            return;
        }
        if matches!(tool, "list_pages" | "new_page" | "select_page" | "navigate_page" | "close_page") {
            known.tabs = section(text, "## Pages\n").map(tabs).unwrap_or_default();
        }
        if matches!(tool, "take_snapshot" | "wait_for") || arguments["includeSnapshot"] == true {
            if let (Some(page), Some(list)) = (page, section(text, "## Latest page snapshot\n")) {
                match page_name(list) {
                    Some(name) => known.tabs.insert(page.to_string(), name),
                    None => known.tabs.remove(&page.to_string()),
                };
                known.on_page.insert(page, items(list));
            }
        }
    }

    /// The card's lines: the tab, what the step touches there, then every other
    /// value in full.
    pub(in crate::harness_chat) fn card(&self, arguments: &Value) -> String {
        let (Ok(known), Some(all)) = (self.0.lock(), arguments.as_object()) else {
            return String::new();
        };
        let page = &arguments["pageId"];
        let (mut lines, mut values) = (Vec::new(), Vec::new());
        if !page.is_null() {
            lines.push(format!("Tab: {}", known.tab(page)));
        }
        for (key, value) in all {
            match (key.as_str(), value) {
                ("pageId", _) | (_, Value::Null | Value::Bool(false)) => {}
                ("uid", uid) => lines.push(format!("On the page: {}", known.item(page, uid))),
                ("from_uid", uid) => lines.push(format!("Drag: {}", known.item(page, uid))),
                ("to_uid", uid) => lines.push(format!("Drop on: {}", known.item(page, uid))),
                ("elements", Value::Array(fields)) => {
                    for field in fields {
                        lines.push(format!("On the page: {}", known.item(page, &field["uid"])));
                        lines.push(shown(&label("value"), &field["value"]));
                    }
                }
                ("type", Value::String(kind)) if kind == "url" => {}
                (key, _) if READING_OPTIONS.contains(&key) => {}
                (key, Value::Array(all)) => values.extend(all.iter().map(|value| shown(&label(key), value))),
                (key, value) => values.push(shown(&label(key), value)),
            }
        }
        lines.extend(values);
        lines.join("\n")
    }
}

impl Known {
    fn tab(&self, page: &Value) -> String {
        match self.tabs.get(&page.to_string()) {
            Some(name) => name.clone(),
            None => format!("number {}. Eva cannot tell which page it shows.", one_line(&page.to_string(), MAX_LABEL)),
        }
    }

    fn item(&self, page: &Value, uid: &Value) -> String {
        let name = page.as_u64().and_then(|page| self.on_page.get(&page)?.get(uid.as_str()?));
        name.cloned().unwrap_or_else(|| format!("item {}. Eva cannot tell its name.", one_line(&uid.to_string(), MAX_LABEL)))
    }
}

fn label(key: &str) -> String {
    let known = match key {
        "url" => "Address",
        "value" | "text" | "promptText" => "Text",
        "key" => "Key",
        "submitKey" => "Then press",
        "action" => "Answer",
        "dblClick" => "Click twice",
        "filePath" => "Save as",
        "filePaths" => "File",
        "type" => "Go",
        "background" => "Open behind the current tab",
        "bringToFront" => "Bring the tab to the front",
        "isolatedContext" => "Private window without your sign-ins",
        "handleBeforeUnload" => "If the page asks before leaving",
        "ignoreCache" => "Load everything again",
        other => return one_line(other, MAX_LABEL),
    };
    known.into()
}

/// One value in full. Its lines are indented, so typed text can never look like
/// a line that Eva wrote.
pub(in crate::harness_chat) fn shown(label: &str, value: &Value) -> String {
    let text = match value {
        Value::String(text) => text.replace("\r\n", "\n"),
        Value::Bool(true) => "yes".into(),
        other => other.to_string(),
    };
    let text = readable(&text);
    let length = text.chars().count();
    if text.is_empty() {
        format!("{label}: (empty)")
    } else if length > LONG_VALUE || text.contains('\n') {
        format!("{label} ({length} characters):\n  {}", text.replace('\n', "\n  "))
    } else {
        format!("{label}: {text}")
    }
}

/// Control characters and those that reorder text become visible codes.
fn readable(text: &str) -> String {
    let hidden = |c: char| {
        (c.is_control() && !matches!(c, '\n' | '\t'))
            || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    text.chars().map(|c| if hidden(c) { c.escape_unicode().to_string() } else { c.to_string() }).collect()
}

fn one_line(text: &str, max: usize) -> String {
    let line = readable(&text.split_whitespace().collect::<Vec<_>>().join(" "));
    if line.chars().count() <= max {
        return line;
    }
    format!("{}…", line.chars().take(max - 1).collect::<String>())
}

/// The text under one of the server's headings.
fn section<'a>(text: &'a str, heading: &str) -> Option<&'a str> {
    let (before, list) = text.split_once(heading)?;
    (!before.contains(DIALOG)).then_some(list)
}

fn tabs(list: &str) -> Labels {
    labels(list, |line| {
        let (id, name) = line.split_once(": ").filter(|(id, _)| id.parse::<u64>().is_ok())?;
        Some((id, one_line(name.strip_suffix(" [selected]").unwrap_or(name), MAX_TAB)))
    })
}

fn items(list: &str) -> Labels {
    labels(list, |line| {
        let (id, name) = line.trim_start().strip_prefix("uid=")?.split_once(' ')?;
        let parts = name.split('"').enumerate().map(|(i, part)| match i % 2 {
            0 => part.split(' ').filter(|word| !JARGON.contains(word)).collect::<Vec<_>>().join(" "),
            _ => part.to_string(),
        });
        Some((id, one_line(&parts.collect::<Vec<_>>().join("\""), MAX_ITEM)))
    })
}

/// The title and address from a snapshot's first line. A page chooses its title
/// and the server does not escape it, so only the last address there is real.
fn page_name(list: &str) -> Option<String> {
    let line = list.lines().find(|line| line.starts_with("uid="))?;
    let (title, address) = line.split_once(" RootWebArea")?.1.rsplit_once(" url=\"")?;
    let address = address.split_once('"')?.0;
    let title = title.split_once('"').and_then(|(_, rest)| rest.rsplit_once('"')).map_or("", |(title, _)| title);
    Some(match one_line(title, MAX_TITLE) {
        title if title.is_empty() => one_line(address, MAX_TAB),
        title => one_line(&format!("{title} ({address})"), MAX_TAB),
    })
}

/// Number and name from each line. A page chooses its own text, so a number
/// that two lines claim gets no name.
fn labels<'a>(list: &'a str, entry: impl Fn(&'a str) -> Option<(&'a str, String)>) -> Labels {
    let mut found: BTreeMap<&str, Option<String>> = BTreeMap::new();
    for (id, name) in list.lines().filter_map(entry) {
        found.entry(id).and_modify(|name| *name = None).or_insert(Some(name));
    }
    found.into_iter().filter_map(|(id, name)| Some((id.to_string(), name?))).collect()
}
