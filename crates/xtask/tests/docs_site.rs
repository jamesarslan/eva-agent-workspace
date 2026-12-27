//! The documentation as pages of the site: menu, links, pictures, size, search and rules.
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use xtask::docs_site::{make, markdown, menu, search, Site, REPOSITORY};
use xtask::workspace_root;

fn site() -> &'static Site {
    static SITE: OnceLock<Site> = OnceLock::new();
    SITE.get_or_init(|| make(&workspace_root().unwrap()).unwrap_or_else(|e| panic!("{e}")))
}

fn text(name: &str) -> &'static str {
    std::str::from_utf8(site().files.get(name).unwrap_or_else(|| panic!("no {name}"))).unwrap()
}

/// Every page as (its address below `docs/`, its HTML).
fn pages() -> impl Iterator<Item = (&'static str, &'static str)> {
    site().files.keys().filter_map(|name| Some((name.strip_suffix("index.html")?, text(name))))
}

/// The values of an attribute, as a browser reads them.
fn values<'a>(html: &'a str, attribute: &str) -> Vec<String> {
    let start = format!(" {attribute}=\"");
    let read = |rest: &'a str| rest.split('"').next().unwrap_or("").replace("&quot;", "\"").replace("&amp;", "&");
    html.split(start.as_str()).skip(1).map(read).collect()
}

/// An address on the page `at` as a path from the top of the site, without its `#part`.
fn from_top(at: &str, target: &str) -> String {
    let mut path: Vec<&str> = std::iter::once("docs").chain(at.split('/')).filter(|step| !step.is_empty()).collect();
    for step in target.split('/') {
        match step {
            "" | "." => {}
            ".." => assert!(path.pop().is_some(), "{at}: {target} leads above the site"),
            step => path.push(step),
        }
    }
    path.join("/")
}

/// A checkout with only the pages of a test. The second page is there for links.
fn small(files: &[(&str, &str)]) -> Result<Site, String> {
    let folder = tempfile::tempdir().unwrap();
    let mut all = BTreeMap::from([
        ("crates/eva-cli/Cargo.toml", "[package]\nversion = \"9.8.7\"\n"),
        ("docs/README.md", "# Demo\n\n## Start\n\n- [One](one.md): the first page.\n- [Two](two.md)\n"),
        ("docs/one.md", "# One\n\nHello.\n"),
        ("docs/two.md", "# Two\n\n## Part\n\n## Part\n"),
        ("docs/images/a.svg", "<svg viewBox=\"0 0 200 100\"></svg>"),
    ]);
    all.extend(files.iter().copied());
    for (name, text) in all {
        let path = folder.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    make(folder.path())
}

fn one(text: &str) -> String {
    let site = small(&[("docs/one.md", text)]).unwrap_or_else(|e| panic!("{e}"));
    let html = String::from_utf8(site.files["one/index.html"].clone()).unwrap();
    html.split_once("<article class=\"article\">\n").unwrap().1.split_once("</article>").unwrap().0.trim().to_string()
}

fn node() -> bool {
    Command::new("node").arg("--version").output().is_ok_and(|out| out.status.success())
}

#[test]
fn every_page_stands_in_the_menu_once_as_its_home() {
    let root = workspace_root().unwrap();
    let mut files: Vec<String> = fs::read_dir(root.join("docs"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".md") && name != "README.md" && !name.starts_with('.'))
        .collect();
    let mut homes = site().menu.homes();
    files.sort();
    homes.sort();
    assert_eq!(files, homes);
    assert_eq!(site().pages, homes.len());
    for name in &homes {
        let page = name.strip_suffix(".md").unwrap();
        let html = text(&format!("{page}/index.html"));
        let menu = html.split_once("<nav class=\"menu\"").unwrap().1.split_once("</nav>").unwrap().0;
        assert_eq!(menu.matches("aria-current=\"page\"").count(), 1, "{page} is marked once in its menu");
        assert!(menu.contains(&format!("href=\"../{page}/\" aria-current=\"page\"")), "{page}");
        assert_eq!(menu.matches("<details name=\"eva-group\" open>").count(), 1, "{page} opens one group");
        for other in &homes {
            assert!(menu.contains(&format!("href=\"../{}/\"", other.strip_suffix(".md").unwrap())), "{page}: {other}");
        }
    }
}

#[test]
fn every_link_picture_and_heading_exists() {
    let root = workspace_root().unwrap();
    let ids: BTreeMap<String, BTreeSet<String>> = pages()
        .map(|(at, html)| (from_top(at, ""), values(html, "id").into_iter().collect()))
        .collect();
    let mut checked = 0;
    for (at, html) in pages() {
        for target in values(html, "href").into_iter().chain(values(html, "src")) {
            if target.starts_with("https://") || target.starts_with("http://") || target.starts_with("mailto:") {
                continue;
            }
            assert!(!target.starts_with('/'), "{at}: {target} forgets that the site lies in a folder");
            checked += 1;
            let (path, part) = target.split_once('#').unwrap_or((&target, ""));
            let there = from_top(at, path);
            if let Some(ids) = ids.get(&there) {
                assert!(path.is_empty() || path.ends_with('/'), "{at}: {target} needs a / at its end");
                assert!(part.is_empty() || ids.contains(part), "{at}: {target} leads to no heading");
            } else if let Some(inside) = there.strip_prefix("docs/").filter(|_| !there.ends_with("docs.css")) {
                assert!(site().files.contains_key(inside), "{at}: {target} is not there");
            } else {
                let file = root.join("site").join(&there);
                assert!(file.is_file() || file.join("index.html").is_file(), "{at}: {target} is not there");
            }
        }
    }
    assert!(checked > 3000, "only {checked} addresses were found");
    for path in &site().outside {
        assert!(root.join(path).exists(), "a page links to `{path}`, which is not in the repository");
    }
}

#[test]
fn the_markdown_twins_lead_to_the_same_places() {
    let root = workspace_root().unwrap();
    for (name, bytes) in site().files.iter().filter(|(name, _)| name.ends_with(".md")) {
        let twin = std::str::from_utf8(bytes).unwrap();
        assert!(!twin.contains("](../"), "{name} links out of the site");
        assert!(!twin.contains("\"../"), "{name} shows a picture from outside the site");
        let source = fs::read_to_string(root.join("docs").join(name)).unwrap().replace("\r\n", "\n");
        assert_eq!(source.lines().count(), twin.lines().count(), "{name} differs in more than its addresses");
        assert_eq!(markdown::headings(&source), markdown::headings(twin), "{name}");
    }
}

#[test]
fn nothing_is_loaded_from_outside_and_the_rule_of_the_page_holds() {
    for (at, html) in pages() {
        assert!(html.contains("Content-Security-Policy\" content=\"default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'"), "{at}");
        for tag in html.split('<').skip(1) {
            let tag = tag.split('>').next().unwrap();
            let name = tag.split_whitespace().next().unwrap_or("");
            let loads = matches!(name, "img" | "script" | "source" | "video" | "iframe")
                || name == "link" && ["stylesheet", "icon", "preload", "apple-touch-icon"].iter().any(|rel| tag.contains(rel));
            assert!(!loads || !tag.contains("//"), "{at} loads <{tag}>");
            assert!(!tag.contains(" style=") && !tag.contains(" onclick="), "{at} has an inline style or script: <{tag}>");
            assert!(name != "style" && (name != "script" || tag.contains(" src=")), "{at}: <{tag}>");
        }
        let mut ids = values(html, "id");
        let all = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(all, ids.len(), "{at} uses an id twice");
        assert_eq!(html.matches("<h1").count(), 1, "{at}");
        assert!(!html.contains("alt=\"\" loading"), "{at} has a picture without words");
    }
}

#[test]
fn pages_and_parts_stay_small() {
    let root = workspace_root().unwrap();
    for (at, html) in pages().filter(|(at, _)| !at.is_empty()) {
        let source = text(&format!("{}.md", at.trim_end_matches('/'))).len();
        // The guides and the short pages are at most 900 words.
        let most = if source < 9_000 { 60_000 } else { 350_000 };
        assert!(html.len() < most, "docs/{at} has {} bytes, more than {most}", html.len());
    }
    assert!(text("index.html").len() < 60_000);
    for name in ["site/docs.css", "site/docs.js"] {
        let size = fs::read_to_string(root.join(name)).unwrap().replace("\r\n", "\n").len();
        assert!(size < 12_288, "{name} has {size} bytes");
    }
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    packed.write_all(text("search.json").as_bytes()).unwrap();
    let size = packed.finish().unwrap().len();
    assert!(size < 200_000, "the search index has {size} bytes when packed");
}

#[test]
fn the_same_pages_give_the_same_bytes() {
    let again = make(&workspace_root().unwrap()).unwrap();
    assert!(site().files == again.files);
    let windows = small(&[("docs/one.md", "# One\r\n\r\nHello.\r\n")]).unwrap();
    assert!(windows.files == small(&[]).unwrap().files);
}

#[test]
fn the_files_for_machines_name_every_page() {
    let (list, map) = (text("llms.txt"), text("sitemap.xml"));
    for name in site().menu.homes() {
        assert_eq!(list.matches(&format!("/docs/{name})")).count(), 1, "{name}");
        assert!(map.contains(&format!("/docs/{}/</loc>", name.strip_suffix(".md").unwrap())), "{name}");
    }
    let robots = fs::read_to_string(workspace_root().unwrap().join("site/robots.txt")).unwrap();
    assert!(robots.contains("/eva-agent-workspace/docs/sitemap.xml"));
}

const PLANNED: &str = "<p align=\"center\">x</p>\n\n# Demo\n\nWords with a [link](one.md).\n\n## Start\n\n\
- [Install Eva](one.md): the first page.\n- `eva look`: [Coming from another agent](two.md): you know [others](https://example.com)\n\n\
## Models\n\n- [Install Eva](one.md) again\n  - [Three](three.md), [Four](four.md): both of them.\n- [Keys](two.md#part): all keys\n\n\
## Reference\n\n- [Five](five.md)\n\n### For contributors\n\n- [Six](six.md): how it is built\n";

#[test]
fn the_menu_reads_folded_pages_second_places_and_headings_in_a_group() {
    let menu = menu::read(PLANNED).unwrap();
    assert_eq!(menu.title, "Demo");
    assert_eq!(menu.homes(), ["one.md", "two.md", "three.md", "four.md", "five.md", "six.md"]);
    let names: Vec<_> = menu.groups.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(names, ["Start", "Models", "Reference"]);
    let models = &menu.groups[1].parts[0].entries;
    assert!(!models[0].home, "the first place of a page is its home");
    let folded: Vec<_> = models[0].children.iter().map(|entry| (entry.label.as_str(), entry.line.as_str())).collect();
    assert_eq!(folded, [("Three", "Both of them."), ("Four", "Both of them.")]);
    assert_eq!((models[1].file.as_str(), models[1].part.as_str()), ("two.md", "#part"));
    assert_eq!(menu.groups[0].parts[0].entries[1].line, "You know others");
    let reference = &menu.groups[2].parts;
    assert_eq!(reference.len(), 2);
    assert!(!reference[0].contributors && reference[1].contributors);

    let page = |title: &'static str| format!("# {title}\n\nText.\n");
    let (three, four, five, six) = (page("Three"), page("Four"), page("Five"), page("Six"));
    let site = small(&[
        ("docs/README.md", PLANNED),
        ("docs/three.md", &three),
        ("docs/four.md", &four),
        ("docs/five.md", &five),
        ("docs/six.md", &six),
    ])
    .unwrap();
    let four = String::from_utf8(site.files["four/index.html"].clone()).unwrap();
    assert!(four.contains("<details open><summary aria-label=\"More about Install Eva\">"), "the fold around a page is open");
    assert!(four.contains("<details name=\"eva-group\" open><summary>Models</summary>"));
    assert!(four.contains("<a class=\"before\" href=\"../three/\">") && four.contains("<a class=\"after\" href=\"../five/\">"));
    let first = String::from_utf8(site.files["index.html"].clone()).unwrap();
    assert!(first.contains("<section class=\"quiet\"><h2>For contributors</h2>"));
}

#[test]
fn todays_index_may_put_pages_below_a_first_heading() {
    let menu = menu::read("# Demo\n\n# Use\n\n## Start\n\n- [One](one.md)\n\n# For contributors\n\n- [Two](two.md)\n").unwrap();
    let groups: Vec<_> = menu.groups.iter().map(|group| (group.name.as_str(), group.parts[0].contributors)).collect();
    assert_eq!(groups, [("Start", false), ("For contributors", true)]);
}

#[test]
fn faults_of_the_pages_are_named_with_their_file() {
    let failure = |files: &[(&str, &str)]| small(files).unwrap_err();
    for (page, words) in [
        ("# One\n\n[x](three.md)\n", "docs/one.md: `three.md` leads to no page"),
        ("# One\n\n[x](two.md#none)\n", "docs/one.md: `two.md#none` leads to no heading"),
        ("# One\n\n[x](#none)\n", "`#none` leads to no heading"),
        ("# One\n\n<iframe src=\"x\"></iframe>\n", "the site knows no `<iframe"),
        ("# One\n\n![x](https://example.com/a.png)\n", "is no PNG or SVG file"),
        ("# One\n\n![x](images/none.png)\n", "tells no width and height"),
        ("# One\n\n# Two\n", "has a second title"),
        ("Hello\n", "has no title"),
        ("# One\n\n<details>\n<summary>x</summary>\n\ny\n", "leaves `<details>` open"),
        ("# One\n\nx\n\n</details>\n", "`</details>` closes nothing"),
        ("# One\n\n## Theme\n", "a name that the page itself uses"),
    ] {
        let said = failure(&[("docs/one.md", page)]);
        assert!(said.contains(words), "{page}: {said}");
    }
    assert!(failure(&[("docs/three.md", "# Three\n")]).contains("does not list `three.md`"));
    assert!(failure(&[("docs/README.md", "# D\n\n## S\n\n- [One](one.md)\n- [Two](two.md)\n- [X](x.md)\n")]).contains("lists `x.md`"));
}

#[test]
fn moved_pages_lead_on() {
    let site = small(&[("site/moved-docs.txt", "# words\n\nold two#part-1\n")]).unwrap();
    let old = String::from_utf8(site.files["old/index.html"].clone()).unwrap();
    assert!(old.contains("content=\"0; url=../two/#part-1\"") && old.contains("href=\"../two/#part-1\""));
    assert!(std::str::from_utf8(&site.files["old.md"]).unwrap().contains("(two.md#part-1)"));
    for (line, words) in [
        ("one two", "still exists"),
        ("old none", "does not exist"),
        ("old two#none", "a heading that does not exist"),
        ("../old two", "no page name"),
        ("old README", "does not exist"),
        ("old", "needs an old and a new name"),
        ("old one\nold two", "twice"),
    ] {
        let said = small(&[("site/moved-docs.txt", line)]).unwrap_err();
        assert!(said.contains(words), "{line}: {said}");
    }
}

#[test]
fn markdown_becomes_the_html_that_the_look_expects() {
    assert_eq!(
        one("# One\n\n| a | b | c |\n|---|---:|:-:|\n| `x<y` | 1 | 2 |\n"),
        "<h1 id=\"one\">One</h1>\n<div class=\"table\"><table>\n<thead><tr><th scope=\"col\">a</th><th scope=\"col\" class=\"right\">b</th><th scope=\"col\" class=\"center\">c</th></tr></thead><tbody>\n<tr><td><code>x&lt;y</code></td><td class=\"right\">1</td><td class=\"center\">2</td></tr>\n</tbody></table></div>"
    );
    let code = one("# One\n\n```sh\n# say hello\neva \"a & b\" # here\n\neva\n```\n\n```text\n# out <b>\n```\n");
    assert!(code.contains("<pre class=\"copyable\"><code><span class=\"note\"># say hello</span>\neva &quot;a &amp; b&quot; # here\n\neva</code></pre>"), "{code}");
    assert!(code.contains("<pre class=\"output\"><code># out &lt;b&gt;</code></pre>"), "{code}");
    let links = one("# One\n\n[a](two.md#part-1) [b](../LICENSE) [c](README.md) [d](#one) [e](https://example.com/?a=1&b=2)\n");
    for part in [
        "href=\"../two/#part-1\"",
        &format!("href=\"{REPOSITORY}/blob/v9.8.7/LICENSE\""),
        "href=\"../\"",
        "href=\"#one\"",
        "href=\"https://example.com/?a=1&amp;b=2\"",
    ] {
        assert!(links.contains(part), "{part}: {links}");
    }
    let more = one("# One\n\n<!-- note -->\n<details>\n<summary>All (+ yes)</summary>\n\n- [ ] do\n\n</details>\n");
    assert!(more.contains("<details>\n<summary>All (+ yes)</summary>") && more.contains("<li><span class=\"box\">☐</span> do"), "{more}");
    assert!(!more.contains("note"), "{more}");
    let rare = one("# One\n\n[a](./two.md#part) b<br>c\n\n<p><img alt=\"A > B&#39;s\" src=\"images/a.svg\" width=\"10\"></p>\n");
    assert!(rare.contains("<a href=\"../two/#part\">") && rare.contains("b<br>c"), "{rare}");
    assert!(rare.contains("alt=\"A > B&#39;s\" width=\"10\" height=\"5\""), "{rare}");
}

#[test]
fn a_picture_follows_the_theme_button_and_the_twin_keeps_its_code() {
    let svg = "<svg viewBox=\"0 0 200 100\"></svg>";
    let page = "# One\n\n<picture>\n  <source media=\"(prefers-color-scheme: dark)\" srcset=\"../brand/dark.svg\">\n  <img alt=\"The &quot;mark&quot;\" src=\"../brand/light.svg\" width=\"50\">\n</picture>\n\n`[x](../LICENSE)`\n\n```sh\n[x](../LICENSE)\n```\n\n[![words](images/a.svg)](../LICENSE \"see ../LICENSE\")\n\n![big](images/a.svg)\n";
    let site = small(&[("docs/one.md", page), ("docs/images/a.svg", svg), ("brand/dark.svg", svg), ("brand/light.svg", svg)]).unwrap();
    let html = String::from_utf8(site.files["one/index.html"].clone()).unwrap();
    assert!(html.contains("<img src=\"../images/brand/dark.svg\" alt=\"The &quot;mark&quot;\" width=\"50\" height=\"25\" loading=\"lazy\" class=\"on-dark\">"), "{html}");
    assert!(html.contains("class=\"on-light\"") && !html.contains("prefers-color-scheme"));
    assert!(html.contains("<a class=\"shot\" href=\"../images/a.svg\"><img src=\"../images/a.svg\" alt=\"big\" width=\"200\""));
    let twin = std::str::from_utf8(&site.files["one.md"]).unwrap();
    assert!(twin.contains("srcset=\"images/brand/dark.svg\"") && twin.contains("src=\"images/brand/light.svg\""), "{twin}");
    assert!(twin.contains("`[x](../LICENSE)`") && twin.contains("\n[x](../LICENSE)\n"), "code stays as it is: {twin}");
    assert!(twin.contains(&format!("[![words](images/a.svg)]({REPOSITORY}/blob/v9.8.7/LICENSE \"see ../LICENSE\")")), "{twin}");
    for name in ["images/a.svg", "images/brand/dark.svg", "images/brand/light.svg"] {
        assert!(site.files.contains_key(name), "{name}");
    }
}

#[test]
fn headings_have_the_names_that_github_gives_them() {
    let ids = |text: &str| markdown::headings(text).into_iter().map(|heading| heading.id).collect::<Vec<_>>();
    assert_eq!(
        ids("# `eva run`: go!\n\n## What's new?\n\n## A & B\n\n## a_b-c\n\n## Öl [x](y.md)\n\n```\n# no\n```\n"),
        ["eva-run-go", "whats-new", "a--b", "a_b-c", "öl-x"]
    );
    assert_eq!(ids("# A\n\n## A\n\n## A 1\n\n## A\n"), ["a", "a-1", "a-1-1", "a-2"]);
}

/// Ask `docs.js` itself, with the index of the real pages.
fn ask(queries: &[&str]) -> Vec<Vec<String>> {
    let script = workspace_root().unwrap().join("site/docs.js");
    let program = "const fs = require('fs');\n\
        const [script, queries] = process.argv.slice(1);\n\
        const [rank, split] = new Function(fs.readFileSync(script, 'utf8') + '; return [evaRank, evaWords];')();\n\
        const index = JSON.parse(fs.readFileSync(0, 'utf8'));\n\
        console.log(JSON.stringify(JSON.parse(queries).map(q => q.startsWith('=') ? split(q) : rank(index, q).map(hit => hit.address))));";
    let mut child = Command::new("node")
        .args(["-e", program, script.to_str().unwrap(), &serde_json::to_string(queries).unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(text("search.json").as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn the_search_finds_the_page_of_a_question() {
    if !node() {
        eprintln!("Node.js is not here, so the order of the search was not checked");
        return;
    }
    let expected = [
        ("own model", vec!["local-models", "models-and-lanes", "model-on-your-graphics-card", "recommended-local-model"]),
        ("undo", vec!["web", "commands", "everyday", "change-many-files"]),
        ("why does she ask", vec!["safety", "why-she-asks"]),
        ("stop", vec!["everyday", "trouble"]),
        ("stop her", vec!["everyday", "trouble"]),
        ("error", vec!["trouble"]),
        ("resume", vec!["everyday"]),
        ("yesterday", vec!["everyday"]),
        ("leave", vec!["everyday", "leave-a-long-job"]),
        ("glossary", vec!["words"]),
        ("lane", vec!["words", "use-a-key-or-a-plan", "models-and-lanes", "local-models"]),
        ("mode", vec!["why-she-asks", "words"]),
        ("chatgpt plan", vec!["agent-sign-ins", "use-a-key-or-a-plan"]),
        ("cost", vec!["cost", "results", "commands"]),
        ("phone", vec!["phone", "answer-from-your-phone", "server"]),
        ("AGENTS.md", vec!["project-rules", "commands", "safety", "memory", "agent-workspaces", "work"]),
        ("models", vec!["models-and-lanes", "local-models", "model-connections", "model-on-your-graphics-card"]),
        ("--check", vec!["commands", "first-steps", "repair-a-failing-test", "scripts-and-ci"]),
        ("telegram", vec!["messaging"]),
        ("batches", vec!["factory-batches"]),
        ("proxies", vec!["models-and-lanes"]),
        ("exit code 6", vec!["commands", "first-steps", "repair-a-failing-test", "scripts-and-ci"]),
        ("/undo", vec!["web", "commands", "everyday", "change-many-files"]),
    ];
    let queries: Vec<&str> = expected.iter().map(|(query, _)| *query).collect();
    for ((query, pages), hits) in expected.iter().zip(ask(&queries)) {
        let first: Vec<&str> = hits.iter().take(3).map(|hit| hit.split('/').next().unwrap()).collect();
        assert!(first.iter().any(|hit| pages.contains(hit)), "`{query}` finds {hits:?}");
        for hit in &hits {
            assert!(site().files.contains_key(&format!("{}/index.html", hit.split('/').next().unwrap())), "{hit}");
        }
    }
    assert!(ask(&["zzqqxx"])[0].is_empty());
    let mixed = "=AGENTS.md --check --output-format -- a--b eva-d Räksmörgås 3½ /undo «x»";
    let ours: Vec<String> = search::words(mixed).collect();
    assert_eq!(ask(&[mixed])[0], ours, "both sides part words in the same way");
}

#[test]
fn the_script_is_plain_and_parses() {
    let root = workspace_root().unwrap();
    let script = fs::read_to_string(root.join("site/docs.js")).unwrap();
    for sink in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "https://", "http://"] {
        assert!(!script.contains(sink), "site/docs.js must not use `{sink}`");
    }
    let look = fs::read_to_string(root.join("site/docs.css")).unwrap();
    assert!(!look.contains("url(") && !look.contains("@import"), "site/docs.css loads nothing");
    if node() {
        let out = Command::new("node").arg("--check").arg(root.join("site/docs.js")).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
}

#[test]
fn the_pages_are_made_from_the_released_docs_before_the_upload() {
    let root = workspace_root().unwrap();
    let flow = fs::read_to_string(root.join(".github/workflows/pages.yml")).unwrap();
    let place = |words: &str| flow.find(words).unwrap_or_else(|| panic!("pages.yml has no `{words}`"));
    let order = [
        place("id: release"),
        place("rm -rf docs"),
        place("git checkout \"v$VERSION\" -- docs brand\n"),
        place("git cat-file -e \"v$VERSION:site/moved-docs.txt\""),
        place("cargo run -p xtask --locked -- docs-site"),
        place("actions/upload-pages-artifact"),
    ];
    assert!(order.is_sorted(), "{order:?}");
    let ignored = fs::read_to_string(root.join(".gitignore")).unwrap();
    assert!(ignored.lines().any(|line| line == "/site/docs/"), "generated pages are not committed");
}
