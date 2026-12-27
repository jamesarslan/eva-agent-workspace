//! A page of the person's Chrome as text and links.
//!
//! The server describes a page the way a screen reader sees it. This turns it into the same shape
//! that `agent_screen/page.js` gives for the agent's own browser, so both are judged by the same
//! rules. Everything here is untrusted page content. What is typed in a field is left out, and so
//! is the content of frames from other sites.
use serde_json::{json, Value};
use std::collections::HashSet;
use url::Url;

const MAX_TEXT: usize = 24_000;
const MAX_LINKS: usize = 80;
const MAX_ADDRESS: usize = 300;

/// Things people type in or choose from. Only their name is read.
const FIELDS: [&str; 5] = ["textbox", "searchbox", "combobox", "spinbutton", "listbox"];
/// Things that are said in one line, whatever they are made of.
const ITEMS: [&str; 14] = [
    "link", "button", "checkbox", "radio", "switch", "tab", "option", "menuitem", "menuitemcheckbox",
    "menuitemradio", "treeitem", "slider", "progressbar", "meter",
];
/// Checks that want to know whether a person is here, by a part of the address of their frame.
const CHECKS: [(&str, &str); 7] = [
    ("/recaptcha/", "reCAPTCHA"),
    ("hcaptcha.com", "hCaptcha"),
    ("challenges.cloudflare.com", "Cloudflare"),
    ("captcha-delivery.com", "DataDome"),
    ("arkoselabs.com", "Arkose Labs"),
    ("funcaptcha.com", "Arkose Labs"),
    ("captcha.awswaf.com", "AWS"),
];
/// What a page says when it wants to know that.
const ASKS_PERSON: [&str; 17] = [
    "just a moment", "checking your browser", "checking if the site connection is secure", "you are human",
    "you're human", "are you a robot", "are you human", "not a robot", "unusual traffic", "automated queries",
    "automated requests", "kein robot", "ungewöhnlichen datenverkehr", "dass sie ein mensch sind", "insan olduğunuzu",
    "robot olmadığınızı", "olağan dışı trafik",
];
const PASSWORD: [&str; 14] = [
    "password", "passwort", "kennwort", "mot de passe", "contraseña", "senha", "wachtwoord", "lösenord", "adgangskode",
    "passord", "hasło", "parola", "şifre", "пароль",
];
const SIGN_IN: [&str; 21] = [
    "sign in", "signin", "log in", "login", "anmelden", "einloggen", "se connecter", "connexion", "iniciar sesión",
    "iniciar sesion", "acceder", "entrar", "accedi", "inloggen", "logga in", "log ind", "logg inn", "giriş yap",
    "oturum aç", "zaloguj", "войти",
];

#[derive(Default)]
struct Reading {
    host: String,
    lines: Vec<String>,
    size: usize,
    links: Vec<Value>,
    known: HashSet<String>,
    fields: Vec<String>,
    /// A link or button that leads to a sign-in.
    offers: bool,
    /// The addresses of the frames that hold a check for a person.
    checks: Vec<(String, &'static str)>,
}

/// The page in a snapshot, or `None` when it shows no document.
pub(super) fn read(snapshot: &Value) -> Option<Value> {
    let address = Url::parse(snapshot["url"].as_str()?).ok()?;
    let mut page = Reading { host: address.host_str().unwrap_or_default().into(), ..Reading::default() };
    page.children(snapshot);
    let (title, text) = (clean(name(snapshot)), page.lines.join("\n"));
    let (login, robot) = (page.login(&address), page.robot(&address, &title, &text));
    Some(json!({
        "page": {"site": address.origin().ascii_serialization(), "title": title},
        "text": text,
        "links": page.links,
        "login": login,
        "robot": robot,
    }))
}

impl Reading {
    fn children(&mut self, node: &Value) {
        for child in node["children"].as_array().into_iter().flatten() {
            self.node(child);
        }
    }

    fn node(&mut self, node: &Value) {
        let (role, name) = (node["role"].as_str().unwrap_or(""), clean(name(node)));
        match role {
            "Iframe" => self.frame(node),
            "InlineTextBox" => (),
            role if FIELDS.contains(&role) => {
                self.put(&format!("({role}: {name})"));
                self.fields.push(name.to_lowercase());
            }
            role if ITEMS.contains(&role) => {
                self.offers |= matches!(role, "link" | "button") && starts_sign_in(&name);
                if role == "link" {
                    self.link(&name, node["url"].as_str().unwrap_or(""));
                }
                self.put(&name);
            }
            "image" | "img" if !name.is_empty() => self.put(&format!("(picture: {name})")),
            _ if only_text(node) => self.put(&if role == "heading" { format!("# {name}") } else { name }),
            _ => self.children(node),
        }
    }

    /// A frame of the same site is part of the page. Another site did not ask to be read here.
    fn frame(&mut self, node: &Value) {
        let inner = node["children"].as_array().and_then(|all| all.iter().find(|n| n["role"] == "RootWebArea"));
        let address = inner.and_then(|n| n["url"].as_str()).unwrap_or("");
        if let Some((_, name)) = CHECKS.iter().find(|(part, _)| address.contains(part)) {
            if !address.contains("size=invisible") {
                self.checks.push((address.into(), name));
                self.put(&format!("(a check for robots by {name}, only the person may answer it)"));
            }
            return;
        }
        let url = Url::parse(address).ok();
        let host = url.as_ref().and_then(Url::host_str).unwrap_or("");
        match inner {
            Some(inner) if host == self.host || address.starts_with("about:") => self.children(inner),
            _ if host.is_empty() => (),
            _ => self.put(&format!("(embedded page from {host}, not readable)")),
        }
    }

    fn put(&mut self, line: &str) {
        let room = MAX_TEXT.saturating_sub(self.size);
        if line.is_empty() || room == 0 || self.lines.last().is_some_and(|last| last == line) {
            return;
        }
        let line: String = line.chars().take(room).collect();
        self.size += line.chars().count() + 1;
        self.lines.push(line);
    }

    fn link(&mut self, name: &str, address: &str) {
        let web = address.starts_with("https://") || address.starts_with("http://");
        if web && !name.is_empty() && address.len() <= MAX_ADDRESS && self.links.len() < MAX_LINKS && self.known.insert(address.into()) {
            self.links.push(json!({"text": name.chars().take(100).collect::<String>(), "url": address}));
        }
    }

    /// Whether the page wants a sign-in: a form for it, a link to it, or neither.
    fn login(&self, address: &Url) -> &'static str {
        let asks = self.fields.iter().any(|name| PASSWORD.iter().any(|word| name.contains(word)));
        if asks || sign_in_path(address.path()) {
            "form"
        } else if self.offers {
            "link"
        } else {
            ""
        }
    }

    /// The name of a check that stands in the way of this page, or nothing.
    fn robot(&self, address: &Url, title: &str, text: &str) -> &'static str {
        if address.path().starts_with("/sorry/") && self.host.split('.').any(|part| part == "google") {
            return "Google";
        }
        let open = |(address, _): &&(String, _)| address.contains("bframe") || address.contains("frame=challenge");
        if let Some((_, name)) = self.checks.iter().find(open) {
            return name;
        }
        if text.chars().count() > 1500 || !self.fields.is_empty() {
            return "";
        }
        if let Some((_, name)) = self.checks.first() {
            return name;
        }
        let said = format!("{title}\n{text}").to_lowercase().replace('’', "'");
        if ASKS_PERSON.iter().any(|words| said.contains(words)) { "a check of the site" } else { "" }
    }
}

fn name(node: &Value) -> &str {
    node["name"].as_str().unwrap_or("")
}

/// Nothing below that its own name does not say.
fn only_text(node: &Value) -> bool {
    let below = node["children"].as_array().map_or(&[][..], Vec::as_slice);
    below.is_empty() || !name(node).is_empty() && below.iter().all(|n| matches!(n["role"].as_str(), Some("StaticText" | "InlineTextBox")))
}

/// Direction marks and other hidden characters could disguise a name.
fn clean(text: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    let plain: String = text.chars().map(|c| if hidden(c) { ' ' } else { c }).collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn starts_sign_in(name: &str) -> bool {
    let name = name.to_lowercase();
    SIGN_IN.iter().any(|words| {
        name.strip_prefix(words).is_some_and(|rest| rest.chars().next().is_none_or(|c| !c.is_alphanumeric()))
    })
}

/// `/login`, `/users/sign_in`, `/account/sso.html` and the like, but not `/blogin`.
fn sign_in_path(path: &str) -> bool {
    let parts: Vec<String> = path.to_lowercase().split(['/', '_', '-', '.']).map(String::from).collect();
    parts.iter().any(|part| matches!(part.as_str(), "login" | "signin" | "sso"))
        || parts.windows(2).any(|two| matches!(two[0].as_str(), "log" | "sign") && two[1] == "in")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(role: &str, name: &str, children: Vec<Value>) -> Value {
        json!({"id": "1_1", "role": role, "name": name, "children": children})
    }
    fn page(url: &str, children: Vec<Value>) -> Value {
        json!({"id": "1_0", "role": "RootWebArea", "name": "Demo mail", "url": url, "children": children})
    }
    fn link(name: &str, url: &str) -> Value {
        json!({"role": "link", "name": name, "url": url, "children": [node("StaticText", name, vec![])]})
    }

    #[test]
    fn a_page_becomes_text_and_links_without_what_is_typed_or_other_sites() {
        let field = json!({"role": "textbox", "name": "Search mail", "value": "private words",
            "children": [node("StaticText", "private words", vec![])]});
        let frame = |url: &str, text: &str| node("Iframe", "", vec![page(url, vec![node("StaticText", text, vec![])])]);
        let seen = read(&page("https://mail.example.com/inbox?user=7", vec![
            node("heading", "Inbox", vec![node("StaticText", "Inbox", vec![])]),
            field,
            link("Invoice \u{202e}from Kim", "https://mail.example.com/m/1"),
            link("Same again", "https://mail.example.com/m/1"),
            link("Not a page", "mailto:kim@example.com"),
            frame("https://mail.example.com/frame", "Part of the mail"),
            frame("about:srcdoc", "The letter"),
            frame("https://ads.example.org/x", "Buy this"),
        ]))
        .unwrap();
        assert_eq!(seen["page"], json!({"site": "https://mail.example.com", "title": "Demo mail"}));
        assert_eq!(
            seen["text"],
            "# Inbox\n(textbox: Search mail)\nInvoice from Kim\nSame again\nNot a page\nPart of the mail\nThe letter\n(embedded page from ads.example.org, not readable)"
        );
        assert_eq!(seen["links"], json!([{"text": "Invoice from Kim", "url": "https://mail.example.com/m/1"}]));
        assert_eq!((&seen["login"], &seen["robot"]), (&json!(""), &json!("")));
        assert!(!seen.to_string().contains("private") && !seen.to_string().contains("user=7"));
    }

    #[test]
    fn a_page_that_wants_a_sign_in_or_a_person_says_so() {
        let text = |words: &str| node("StaticText", words, vec![]);
        let check = |url: &str| node("Iframe", "", vec![page(url, vec![text("I'm not a robot")])]);
        for (url, children, login, robot) in [
            ("https://example.com/", vec![node("textbox", "Your password", vec![])], "form", ""),
            ("https://example.com/users/sign_in", vec![text("Welcome")], "form", ""),
            ("https://example.com/blogin", vec![text("Welcome")], "", ""),
            ("https://example.com/", vec![link("Log in", "https://example.com/in")], "link", ""),
            ("https://example.com/", vec![node("button", "Sign in with a key", vec![])], "link", ""),
            ("https://example.com/", vec![link("Login problems? Entrarse", "https://example.com/help")], "link", ""),
            ("https://example.com/", vec![link("Signing in", "https://example.com/help")], "", ""),
            ("https://example.com/", vec![check("https://www.google.com/recaptcha/api2/anchor?k=1")], "", "reCAPTCHA"),
            ("https://example.com/", vec![check("https://www.google.com/recaptcha/api2/anchor?size=invisible")], "", ""),
            ("https://example.com/", vec![text("Verify that you are human")], "", "a check of the site"),
            ("https://www.google.com/sorry/index", vec![text("Unusual traffic")], "", "Google"),
        ] {
            let seen = read(&page(url, children)).unwrap();
            assert_eq!((seen["login"].as_str(), seen["robot"].as_str()), (Some(login), Some(robot)), "{seen}");
        }
        // A check below a long page does not stand in the way.
        let long = vec![text(&"words ".repeat(400)), check("https://hcaptcha.com/box")];
        assert_eq!(read(&page("https://example.com/", long)).unwrap()["robot"], "");
        assert_eq!(read(&json!({"role": "RootWebArea"})), None);
    }

    #[test]
    fn a_long_page_is_cut() {
        let lines = (0..4000).map(|n| node("StaticText", &format!("line number {n}"), vec![])).collect();
        let seen = read(&page("https://example.com/", lines)).unwrap();
        assert!(seen["text"].as_str().unwrap().chars().count() <= MAX_TEXT);
    }
}
