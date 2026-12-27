//! The frame around a page: head, menu, contents and foot, and the files for machines.

use super::markdown::{escape, Heading, Page};
use super::menu::{Entry, Menu};
use super::search::cut;
use super::{stem, Library, INDEX, REPOSITORY, SITE};

/// Names that the frame uses. A heading with one of them would be hidden behind it.
pub(super) const OWN_IDS: &[&str] = &["theme", "eva-main", "eva-menu", "eva-parts", "eva-search", "eva-hits"];

const RULE: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'";
const THEME: &str = r#"<button id="theme" hidden aria-label="Switch theme" class="icon">
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 14A9 9 0 0 1 10 4a8.6 8.6 0 1 0 10 10Z"/></svg>
        <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1 1m12 12 1 1M5 19l1-1M18 6l1-1"/></svg>
      </button>"#;
const FIND: &str = r#"<button class="find" type="button" hidden><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="6.5"/><path d="m16 16 5 5"/></svg><span>Search</span><kbd>/</kbd></button>"#;

/// What the frame has to know about the page inside it.
struct Frame<'a> {
    /// The way to the top of the site.
    root: &'a str,
    title: &'a str,
    description: &'a str,
    /// Below `docs/`.
    address: &'a str,
    twin: &'a str,
    class: &'a str,
    version: &'a str,
}

fn frame(page: &Frame<'_>, inside: &str) -> String {
    let Frame { root, address, twin, class, version, .. } = page;
    let (title, description) = (escape(page.title), escape(page.description));
    let kind = if address.is_empty() { "website" } else { "article" };
    format!(
        r##"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta http-equiv="Content-Security-Policy" content="{RULE}">
  <meta name="referrer" content="no-referrer">
  <meta name="color-scheme" content="light dark">
  <title>{title}</title>
  <meta name="description" content="{description}">
  <link rel="canonical" href="{SITE}docs/{address}">
  <link rel="alternate" type="text/markdown" href="{root}docs/{twin}" title="This page in Markdown">
  <link rel="alternate" type="text/plain" href="{root}docs/llms.txt" title="Documentation for agents">
  <meta property="og:type" content="{kind}">
  <meta property="og:title" content="{title}">
  <meta property="og:description" content="{description}">
  <meta property="og:url" content="{SITE}docs/{address}">
  <meta property="og:image" content="{SITE}assets/eva-workflow.png">
  <meta name="twitter:card" content="summary_large_image">
  <link rel="icon" type="image/svg+xml" href="{root}assets/eva-app-dark.svg">
  <link rel="apple-touch-icon" href="{root}assets/eva-180.png">
  <link rel="preload" href="{root}assets/fonts/space-grotesk-latin-700-normal.woff2" as="font" type="font/woff2" crossorigin>
  <link rel="stylesheet" href="{root}styles.css">
  <link rel="stylesheet" href="{root}docs.css">
  <script src="{root}app.js"></script>
  <script src="{root}docs.js" defer></script>
</head>
<body class="docs{class}">
  <a class="skip" href="#eva-main">Skip to content</a>
  <header class="wrap nav">
    <a class="brand" href="{root}"><img src="{root}assets/eva-app-dark.svg" width="36" height="36" alt="">Eva</a>
    <nav aria-label="Main">
      <a href="{root}">Overview</a><a href="{root}docs/"{here}>Docs</a><a href="{root}demos/">Demos</a>
    </nav>
    <div class="tools">
      {THEME}
      <a class="button small" href="{REPOSITORY}">GitHub <span aria-hidden="true">↗</span></a>
    </div>
  </header>
{inside}
  <footer class="wrap"><a class="brand" href="{root}"><img src="{root}assets/eva-app-dark.svg" width="32" height="32" alt="">Eva</a>
    <span>Eva {version}</span><a href="{root}docs/">All pages</a><a href="{root}docs/llms.txt">llms.txt</a><a href="{REPOSITORY}">GitHub ↗</a>
  </footer>
</body>
</html>
"##,
        here = if address.is_empty() { " aria-current=\"page\"" } else { " aria-current=\"true\"" },
    )
}

pub(super) fn article(
    library: &Library,
    menu: &Menu,
    name: &str,
    page: &Page,
    before: Option<&String>,
    after: Option<&String>,
) -> String {
    let all = menu.all();
    let home = |file: &str| all.iter().find(|(_, _, entry)| entry.home && entry.file == file);
    let group = home(name).map_or("", |(group, _, _)| group.name.as_str());
    let parts: Vec<&Heading> =
        library.headings[name].iter().filter(|heading| matches!(heading.level, 2 | 3)).collect();
    let contents = contents(&parts);
    let fold = if parts.is_empty() {
        ""
    } else {
        r#"<details class="fold parts-fold" name="eva-fold"><summary>On this page</summary></details>"#
    };
    let next = |file: Option<&String>, side: &str, word: &str| {
        file.and_then(|file| home(file)).map_or(String::new(), |(_, _, entry)| {
            let address = stem(&entry.file);
            format!(r#"<a class="{side}" href="../{address}/"><span>{word}</span> {}</a>"#, escape(&entry.label))
        })
    };
    let inside = format!(
        r##"  <div class="wrap sheet">
    <div class="bar">
      <details class="fold menu-fold" name="eva-fold"><summary>Menu</summary></details>
      {menu}
      {fold}
      {contents}
      {FIND}
    </div>
    <main id="eva-main">
      <div class="above"><p class="eyebrow"><i></i> {group}</p><p class="aside"><button class="copy-page" type="button" hidden>Copy page</button><a href="../{name}">Markdown</a></p></div>
      <article class="article">
{html}      </article>
      <nav class="turn" aria-label="Previous and next page">{before}{after}</nav>
      <p class="aside"><a href="{REPOSITORY}/edit/main/docs/{name}">Edit this page on GitHub ↗</a></p>
    </main>
  </div>"##,
        menu = side_menu(menu, name),
        group = escape(group),
        html = page.html,
        before = next(before, "before", "Previous"),
        after = next(after, "after", "Next"),
    );
    let title = format!("{} · Eva documentation", page.title);
    let description = if page.lead.is_empty() { page.title.clone() } else { cut(&page.lead, 180) };
    let frame_of = Frame {
        root: "../../",
        title: &title,
        description: &description,
        address: &format!("{}/", stem(name)),
        twin: name,
        class: "",
        version: &library.version,
    };
    frame(&frame_of, &inside)
}

/// `##` and `###`, the second folded under the first.
fn contents(parts: &[&Heading]) -> String {
    if parts.is_empty() {
        return String::new();
    }
    let link = |heading: &Heading| format!("<a href=\"#{}\">{}</a>", escape(&heading.id), escape(&heading.text));
    let mut html = String::from(r#"<nav class="parts" id="eva-parts" aria-label="On this page"><p class="eyebrow">On this page</p><ul>"#);
    let mut rest = parts;
    while let Some((first, others)) = rest.split_first() {
        let below = others.iter().take_while(|heading| heading.level == 3).count();
        let (own, later) = others.split_at(below);
        rest = later;
        html.push_str(&format!("<li>{}", link(first)));
        if !own.is_empty() {
            html.push_str("<ul>");
            for heading in own {
                html.push_str(&format!("<li>{}</li>", link(heading)));
            }
            html.push_str("</ul>");
        }
        html.push_str("</li>");
    }
    html.push_str("</ul></nav>");
    html
}

fn side_menu(menu: &Menu, name: &str) -> String {
    let index = name == INDEX;
    let up = if index { "" } else { "../" };
    let mut html = format!(r#"<nav class="menu" id="eva-menu" aria-label="Documentation">{FIND}"#);
    html.push_str(&if index {
        "<a class=\"all\" href=\"./\" aria-current=\"page\">All pages</a>".to_string()
    } else {
        format!("<a class=\"all\" href=\"{up}\">All pages</a>")
    });
    for (place, group) in menu.groups.iter().enumerate() {
        let entries = || group.parts.iter().flat_map(|part| &part.entries);
        let here = entries().flat_map(Entry::all).any(|entry| entry.home && entry.file == name) || index && place == 0;
        html.push_str(&format!(
            "\n<details name=\"eva-group\"{}><summary>{}</summary>",
            if here { " open" } else { "" },
            escape(&group.name)
        ));
        for part in &group.parts {
            if let Some(heading) = &part.heading {
                html.push_str(&format!("<p>{}</p>", escape(heading)));
            }
            html.push_str("<ul>");
            for entry in &part.entries {
                menu_entry(&mut html, entry, name, up);
            }
            html.push_str("</ul>");
        }
        html.push_str("</details>");
    }
    html.push_str("</nav>");
    html
}

fn address(entry: &Entry, up: &str) -> String {
    format!("{up}{}/{}", stem(&entry.file), escape(&entry.part))
}

fn menu_entry(html: &mut String, entry: &Entry, name: &str, up: &str) {
    let here = entry.home && entry.file == name;
    html.push_str(&format!(
        "<li><a href=\"{}\"{}>{}</a>",
        address(entry, up),
        if here { " aria-current=\"page\"" } else { "" },
        escape(&entry.label)
    ));
    if !entry.children.is_empty() {
        let open = entry.children.iter().flat_map(Entry::all).any(|child| child.home && child.file == name);
        html.push_str(&format!(
            "<details{}><summary aria-label=\"More about {}\"></summary><ul>",
            if open || here { " open" } else { "" },
            escape(&entry.label)
        ));
        for child in &entry.children {
            menu_entry(html, child, name, up);
        }
        html.push_str("</ul></details>");
    }
    html.push_str("</li>");
}

/// The first page: every group with its pages and their lines.
pub(super) fn index(library: &Library, menu: &Menu) -> String {
    let mut groups = String::new();
    for (place, group) in menu.groups.iter().enumerate() {
        for part in &group.parts {
            let name = part.heading.as_ref().unwrap_or(&group.name);
            groups.push_str(&format!(
                "\n      <section{}><h2>{}</h2><ul>",
                match (place, part.contributors) {
                    (0, _) => " class=\"first\"",
                    (_, true) => " class=\"quiet\"",
                    _ => "",
                },
                escape(name)
            ));
            for entry in &part.entries {
                groups.push_str(&format!(
                    "<li><a href=\"{}\">{}</a>",
                    address(entry, ""),
                    escape(&entry.label)
                ));
                if !entry.line.is_empty() {
                    groups.push_str(&format!(" <span>{}</span>", escape(&entry.line)));
                }
                if !entry.children.is_empty() {
                    let below: Vec<String> = entry
                        .children
                        .iter()
                        .flat_map(Entry::all)
                        .map(|child| format!("<a href=\"{}\">{}</a>", address(child, ""), escape(&child.label)))
                        .collect();
                    groups.push_str(&format!("<p class=\"below\">{}</p>", below.join(" ")));
                }
                groups.push_str("</li>");
            }
            groups.push_str("</ul></section>");
        }
    }
    let inside = format!(
        r##"  <div class="wrap sheet">
    <div class="bar">
      <details class="fold menu-fold" name="eva-fold"><summary>Menu</summary></details>
      {menu}
      {FIND}
    </div>
    <main id="eva-main">
      <p class="eyebrow"><i></i> Eva {version}</p>
      <h1>{title}</h1>
      <p class="lead">Install Eva, give her a job, and look up the rest when you need it.</p>
      <div class="groups">{groups}
      </div>
    </main>
  </div>"##,
        menu = side_menu(menu, INDEX),
        version = library.version,
        title = escape(&menu.title),
    );
    let frame_of = Frame {
        root: "../",
        title: &menu.title,
        description: "Install Eva, give her a job, and look up commands, models, computers and safety. With search.",
        address: "",
        twin: INDEX,
        class: " start",
        version: &library.version,
    };
    frame(&frame_of, &inside)
}

fn moved_address(new: &str) -> String {
    let (page, part) = new.split_once('#').map_or((new, String::new()), |(page, part)| (page, format!("#{part}")));
    format!("{page}/{part}")
}

/// A page at an old address. It leads on without a script.
pub(super) fn moved(new: &str) -> String {
    let there = moved_address(new);
    let there = escape(&there);
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta http-equiv="Content-Security-Policy" content="{RULE}">
  <meta http-equiv="refresh" content="0; url=../{there}">
  <meta name="robots" content="noindex">
  <title>This page has moved · Eva documentation</title>
  <link rel="canonical" href="{SITE}docs/{there}">
  <link rel="stylesheet" href="../../styles.css">
</head>
<body><p class="wrap section">This page has moved. <a href="../{there}">Go to the new one</a>.</p></body>
</html>
"#
    )
}

pub(super) fn moved_twin(new: &str) -> String {
    let (page, part) = new.split_once('#').map_or((new, String::new()), |(page, part)| (page, format!("#{part}")));
    format!("# This page has moved\n\nRead [the new one]({page}.md{part}).\n")
}

/// `docs/llms.txt`: title, address and one line for each page.
pub(super) fn for_machines(library: &Library, menu: &Menu) -> String {
    let mut text = format!(
        "# {}\n\n> Eva {}. Each address is one page in plain Markdown.\n",
        menu.title, library.version
    );
    let mut last = String::new();
    for (group, part, entry) in menu.all().into_iter().filter(|(_, _, entry)| entry.home) {
        let name = match &part.heading {
            Some(heading) => format!("{}: {heading}", group.name),
            None => group.name.clone(),
        };
        if name != last {
            text.push_str(&format!("\n## {name}\n\n"));
            last = name;
        }
        let line = if entry.line.is_empty() { String::new() } else { format!(": {}", entry.line) };
        text.push_str(&format!("- [{}]({SITE}docs/{}){line}\n", entry.label, entry.file));
    }
    text
}

pub(super) fn sitemap(menu: &Menu) -> String {
    let mut text = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    text.push_str(&format!("  <url><loc>{SITE}docs/</loc></url>\n"));
    for name in menu.homes() {
        text.push_str(&format!("  <url><loc>{SITE}docs/{}/</loc></url>\n", stem(&name)));
    }
    text.push_str("</urlset>\n");
    text
}
