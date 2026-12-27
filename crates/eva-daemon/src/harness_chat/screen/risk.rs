//! Which clicks a person may allow for a whole site at once. A click counts
//! as plain only when Eva can read what it does and nothing in it looks like
//! paying, sending, deleting, signing in, a download or an upload. Anything
//! unclear asks every time.
use crate::agent_screen::Action;
use eva_approvals::reason::{PAGE_ACTS, PAGE_STEP, PAGE_UNCLEAR};
use eva_approvals::{Kind, Step};
use serde_json::Value;

/// Beginnings of words, in the languages Eva's users browse most.
#[rustfmt::skip]
const STARTS: &[&str] = &[
    // English
    "pay", "purchas", "order", "checkout", "donat", "subscri", "unsubscri", "send", "submit", "post",
    "publish", "share", "sharing", "reply", "comment", "delet", "remov", "discard", "eras", "deactivat", "login",
    "logout", "logon", "signin", "signup", "signout", "regist", "password", "passcode", "authori", "allow", "grant",
    "accept", "agree", "confirm", "transfer", "withdraw", "invest", "upload", "download", "install", "export", "reset",
    "revok", "approv", "reserv", "join", "cancel", "invit", "verif",
    // German
    "kauf", "bestell", "bezahl", "zahl", "sende", "absend", "abschick", "schick", "veröffentlich", "lösch", "entfern",
    "anmeld", "abmeld", "einlogg", "auslogg", "registr", "abonn", "kündig", "buchen", "bestätig", "überweis", "herunterlad",
    "hochlad", "teilen", "zustimm", "akzept", "passwort", "spend", "stornier", "absag",
    // French
    "achet", "achat", "commande", "paie", "paye", "envoy", "publier", "supprim", "effac", "connex", "connect", "déconn",
    "inscri", "télécharg", "valid", "partag", "virement", "réserv", "annul",
    // Spanish and Portuguese
    "compra", "paga", "pedido", "envia", "envío", "elimin", "borra", "sesión", "suscri", "descarg", "subir",
    "acept", "contraseña", "excluir", "apaga", "entrar", "cadastr", "assin", "baixar", "aceita",
    // Italian
    "acquist", "invia", "pubblic", "cancell", "acced", "abbon", "conferm", "scaric", "caric", "accett", "prenot",
    // Dutch
    "koop", "kopen", "betaal", "betal", "verzend", "verstuur", "plaats", "verwijder", "inlog", "aanmeld", "bevestig",
    // Swedish, Danish and Norwegian
    "köp", "køb", "kjøp", "beställ", "skicka", "radera", "logg", "prenumer", "bekräft", "ladda", "godkänn", "slet",
    // Turkish and Polish
    "satın", "öde", "gönder", "giriş", "kaydol", "onayla", "indir", "yükle", "zapła", "wyśl", "usuń", "zalog",
    "zarejestr", "potwierd", "pobierz",
];
/// Words that count only when they stand alone.
const WORDS: &[&str] = &["buy", "bid", "sell", "sent", "sign", "log", "book", "tweet", "bort", "ordina", "sil", "kup"];
/// Buttons that agree to something said elsewhere on the page.
#[rustfmt::skip]
const YES: &[&str] = &[
    "yes", "ok", "okay", "continue", "proceed", "finish", "next step", "do it", "ja", "weiter", "fortfahren", "oui",
    "continuer", "sí", "si", "continuar", "sim", "sì", "continua", "doorgaan", "fortsätt", "devam", "evet", "tak", "dalej",
];
/// Parts of an address that do something, or belong to a page that does.
#[rustfmt::skip]
const PATHS: &[&str] = &[
    "delete", "remove", "logout", "signout", "login", "signin", "signup", "register", "checkout", "pay", "payment",
    "payments", "buy", "purchase", "unsubscribe", "subscribe", "download", "confirm", "cancel", "upload", "transfer",
    "auth", "oauth", "password",
];
#[rustfmt::skip]
const FILES: &[&str] = &[
    "zip", "dmg", "exe", "msi", "pkg", "deb", "rpm", "apk", "tar", "gz", "tgz", "7z", "rar", "iso", "pdf", "csv", "doc",
    "docx", "xls", "xlsx", "ppt", "pptx", "jar", "bin", "sh", "bat",
];

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

fn risky(text: &str) -> bool {
    words(text)
        .iter()
        .any(|w| WORDS.contains(&w.as_str()) || STARTS.iter().any(|start| w.starts_with(start)))
}

fn risky_path(path: &str) -> bool {
    words(path).iter().any(|w| PATHS.contains(&w.as_str()))
}

/// Eva knows no words of other scripts, and a bare symbol says nothing.
fn readable(name: &str) -> bool {
    let latin = |c: char| c.is_ascii() || matches!(c, '\u{c0}'..='\u{24f}');
    name.chars().any(char::is_alphanumeric) && name.chars().filter(|c| c.is_alphabetic()).all(latin)
}

/// Whether an address only shows a page, as far as its words tell. A signed-in browser must not be
/// sent to one that signs out, deletes, pays or downloads without a question.
pub(super) fn plain_page(url: &url::Url) -> bool {
    let file = url.path().rsplit('/').next().and_then(|last| last.rsplit_once('.'));
    matches!(url.scheme(), "http" | "https")
        && !file.is_some_and(|(_, end)| FILES.contains(&end.to_lowercase().as_str()))
        && !risky_path(url.path())
        && !risky_path(url.query().unwrap_or(""))
}

/// Whether "allow clicks on this site" covers this item. `name` is what the card says, and `words`
/// has all of a longer one.
pub(super) fn plain_click(target: &Value) -> bool {
    let text = |key: &str| target[key].as_str().unwrap_or("");
    let (role, name) = (text("role"), text("name"));
    let known = matches!(
        role,
        "link" | "button" | "tab" | "checkbox" | "radio" | "switch" | "option" | "treeitem"
            | "menuitem" | "menuitemcheckbox" | "menuitemradio" | "clickable" | "select" | "textbox" | "combobox"
    );
    if !known
        || !readable(name)
        || target["submits"] != false
        || target["download"] != false
        || target["framed"] != false
        || target["secret"] != false
        || risky(name)
        || risky(text("words"))
        || risky(text("asks"))
        || risky_path(text("path"))
        || YES.contains(&name.to_lowercase().as_str())
    {
        return false;
    }
    role != "link" || !text("href").ends_with(CUT) && url::Url::parse(text("href")).is_ok_and(|url| plain_page(&url))
}

/// The end of an address that was too long to keep all of it.
const CUT: char = '…';

/// Parts of an address that already do something when it is opened.
#[rustfmt::skip]
const DOES: &[&str] = &[
    "delete", "remove", "logout", "signout", "checkout", "pay", "payment", "payments", "buy", "purchase", "unsubscribe",
    "subscribe", "confirm", "cancel", "transfer", "oauth", "authorize",
];

/// What Eva can tell about a step: that it acts on the world, or that nobody can say what it does.
pub(super) fn kept(action: &Action, target: &Value) -> Option<&'static str> {
    let text = |key: &str| target[key].as_str().unwrap_or("");
    let page = text("path");
    if action.surface == "desktop" {
        return Some(PAGE_UNCLEAR);
    }
    let item = || {
        if !readable(text("name")) || target["framed"] != false {
            return Some(PAGE_UNCLEAR);
        }
        let acts = target["secret"] != false || risky(text("name")) || risky(text("words")) || risky(text("asks")) || YES.contains(&text("name").to_lowercase().as_str());
        acts.then_some(PAGE_ACTS)
    };
    let address = |url: &str| {
        if url.ends_with(CUT) {
            return Some(PAGE_UNCLEAR);
        }
        let does = words(url).iter().any(|w| DOES.contains(&w.as_str()));
        does.then_some(PAGE_ACTS)
    };
    let here = risky_path(page).then_some(PAGE_ACTS);
    match action.op.as_str() {
        "open" => address(&action.url),
        "back" | "forward" | "new" | "tab" | "close" | "dismiss" => None,
        "reload" => here,
        "accept" => {
            let ask = target["dialog"]["text"].as_str().unwrap_or("");
            if readable(ask) { risky(ask).then_some(PAGE_ACTS).or(here) } else { Some(PAGE_UNCLEAR) }
        }
        "click" => item().or(here).or(address(text("href"))).or((target["download"] != false).then_some(PAGE_ACTS)),
        // Only Enter can send what is in a field.
        "type" | "pick" | "key" if action.enter || action.key == "Enter" => item().or(here),
        "type" | "pick" | "key" => (target["secret"] == true).then_some(PAGE_ACTS).or(here),
        _ => Some(PAGE_UNCLEAR),
    }
}

/// The step as the modes judge it. Moving between open pages only looks. A plain click is an
/// ordinary step of work. Everything else asks, unless the person allowed everything. A public page
/// opens without this question (`public.rs`).
pub(super) fn step(action: &Action, kept: Option<&'static str>, plain_click: bool) -> Step {
    let looks = matches!(action.op.as_str(), "forward" | "new" | "tab" | "close" | "dismiss" | "reload");
    match kept {
        Some(reason) => Step::new(Kind::Acts).with(Some(reason)),
        None if looks => Step::new(Kind::Web),
        None if plain_click => Step::new(Kind::Acts),
        None => Step::new(Kind::Acts).with(Some(PAGE_STEP)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target(role: &str, name: &str) -> Value {
        json!({"role":role,"name":name,"href":"https://example.com/guide","path":"/","asks":"",
            "submits":false,"download":false,"framed":false,"secret":false})
    }

    #[test]
    fn only_clear_and_harmless_clicks_can_be_allowed_for_a_site() {
        for (role, name) in [("link", "Learn more"), ("button", "Next"), ("tab", "Returns"), ("link", "Page 2"), ("button", "Silver kettle"), ("button", "Show details")] {
            assert!(plain_click(&target(role, name)), "{name}");
        }
        for name in [
            "Pay now", "Buy", "Place order", "Send", "Delete draft", "Sign in", "Log out", "Subscribe", "Confirm",
            "Jetzt kaufen", "Löschen", "Envoyer", "Eliminar", "Paga ora", "Betala", "购买", "×", "", "OK", "Continue",
        ] {
            assert!(!plain_click(&target("button", name)), "{name}");
        }
        assert!(!plain_click(&target("", "Learn more")));
        assert!(!plain_click(&target("file upload", "Picture")));
        for (key, value) in [
            ("submits", json!(true)), ("download", json!(true)), ("framed", json!(true)), ("secret", json!(true)),
            ("words", json!("Learn more, and delete the account")), ("asks", json!("Delete this file? Yes No")), ("path", json!("/checkout/step-2")),
            ("href", json!("https://example.com/files/setup.dmg")), ("href", json!("https://example.com/item?action=delete")),
            ("href", json!("mailto:user@example.com")), ("href", json!("")), ("href", json!("https://example.com/a…")),
        ] {
            let mut item = target("link", "Learn more");
            item[key] = value;
            assert!(!plain_click(&item), "{key}");
        }
        // Missing facts count as unclear.
        assert!(!plain_click(&json!({"role":"button","name":"Next"})));
    }

    #[test]
    fn a_session_wide_yes_leaves_acting_and_unclear_steps_to_the_person() {
        let step = |op: &str| Action { op: op.into(), ..Default::default() };
        let open = |url: &str| kept(&Action { url: url.into(), ..step("open") }, &Value::Null);
        for url in ["https://example.com/login", "https://example.com/docs?page=2", "http://localhost:3000/cart"] {
            assert_eq!(open(url), None, "{url}");
        }
        for url in ["https://example.com/item?action=delete", "https://example.com/checkout", "https://example.com/oauth/authorize", "https://example.com/unsubscribe?id=1"] {
            assert!(open(url).is_some(), "{url}");
        }
        let search = target("button", "Search");
        assert_eq!(kept(&step("click"), &json!({"role":"button","name":"Search","href":"","path":"/","asks":"","submits":true,"download":false,"framed":false,"secret":false})), None);
        for name in ["Pay now", "Send", "Delete draft", "OK", "", "×"] {
            assert!(kept(&step("click"), &target("button", name)).is_some(), "{name}");
        }
        for (key, value) in [("words", json!("Search and delete")), ("download", json!(true)), ("framed", json!(true)), ("secret", json!(true)), ("path", json!("/checkout"))] {
            let mut item = search.clone();
            item[key] = value;
            assert!(kept(&step("click"), &item).is_some(), "{key}");
        }
        assert!(kept(&step("click"), &json!({"role":"button","name":"Search"})).is_some(), "missing facts are unclear");

        let field = target("textbox", "Search");
        assert_eq!(kept(&step("type"), &field), None);
        let enter = Action { enter: true, ..step("type") };
        assert_eq!(kept(&enter, &field), None);
        assert!(kept(&enter, &target("textbox", "Reply to Alex")).is_some());
        assert!(kept(&step("type"), &json!({"role":"textbox","name":"Password","path":"/","secret":true})).is_some());
        let dialog = |text: &str| json!({"path":"/","dialog":{"text":text}});
        assert_eq!(kept(&step("accept"), &dialog("Leave this page?")), None);
        assert!(kept(&step("accept"), &dialog("Delete all files?")).is_some());
        assert!(kept(&Action { surface: "desktop".into(), ..step("click") }, &search).is_some());
        assert!(kept(&step("something new"), &search).is_some());
    }
}
