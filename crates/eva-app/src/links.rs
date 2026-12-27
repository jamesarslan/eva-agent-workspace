//! Where an address goes: Eva's own pages stay in the window, everything else is the browser's.
use crate::home::Address;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goes {
    Inside,
    /// The person's normal browser, or the program that macOS keeps for it, such as Mail.
    Outside,
    Nowhere,
}

/// Decide for the main page of a window. Frames inside a page are the page's own matter.
pub fn goes(url: &str, own: &Address) -> Goes {
    let origin = own.origin();
    let is_own = |url: &str| url.strip_prefix(&origin).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']));
    let Some((scheme, rest)) = url.split_once(':') else { return Goes::Nowhere };
    match scheme.to_ascii_lowercase().as_str() {
        "http" if is_own(url) => Goes::Inside,
        "http" | "https" if rest.len() > 2 && rest.starts_with("//") => Goes::Outside,
        "blob" if is_own(rest) => Goes::Inside,
        "about" if matches!(rest, "blank" | "srcdoc") => Goes::Inside,
        "mailto" | "tel" => Goes::Outside,
        _ => Goes::Nowhere,
    }
}

/// The page (`#/...`) of a link that came with a notification. Only a link to this Eva counts.
pub fn page<'a>(link: &'a str, own: &Address) -> Option<&'a str> {
    let rest = link.strip_prefix(&format!("http://127.0.0.1:{}/", own.port))?;
    let safe = rest.chars().all(|c| c.is_ascii_alphanumeric() || "#/?=&%-_.~".contains(c));
    (rest.starts_with("#/") && safe).then_some(rest)
}

/// Go to a page without loading the window again, so that a half-written message stays.
pub fn go_script(page: &str) -> String {
    format!("location.hash={}", serde_json::Value::from(page))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_evas_own_pages_stay_in_the_window() {
        let own = Address::of_bind("127.0.0.1:4310").unwrap();
        for url in ["http://127.0.0.1:4310", "http://127.0.0.1:4310/app/#/chat", "blob:http://127.0.0.1:4310/1-2", "about:blank"] {
            assert_eq!(goes(url, &own), Goes::Inside, "{url}");
        }
        for url in [
            "https://accounts.example.com/sign-in", "http://127.0.0.1:43100/", "http://127.0.0.1:4310.example.com/",
            "http://127.0.0.1:4310@example.com/", "http://127.0.0.1:8085/callback", "mailto:someone@example.com",
        ] {
            assert_eq!(goes(url, &own), Goes::Outside, "{url}");
        }
        for url in ["file:///etc/hosts", "javascript:alert(1)", "data:text/html,x", "http:", "x-apple.systempreferences:x", "about:config", "", "blob:https://example.com/1"] {
            assert_eq!(goes(url, &own), Goes::Nowhere, "{url}");
        }
    }

    #[test]
    fn a_notification_opens_only_a_page_of_this_eva() {
        let own = Address::of_bind("0.0.0.0:4310").unwrap();
        assert_eq!(page(&eva_notify::link("0.0.0.0:4310", "#/routines?routine=r-1"), &own), Some("#/routines?routine=r-1"));
        for link in ["http://127.0.0.1:4390/#/chat", "https://example.com/#/chat", "http://127.0.0.1:4310/api/x", "http://127.0.0.1:4310/#/a\");alert(1)", ""] {
            assert_eq!(page(link, &own), None, "{link}");
        }
        assert_eq!(go_script("#/work/s/ws_1"), "location.hash=\"#/work/s/ws_1\"");
    }
}
