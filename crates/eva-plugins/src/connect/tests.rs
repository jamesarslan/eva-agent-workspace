use super::found::{found, Places};
use super::*;
use crate::catalog::{FieldKind, ServerTemplate};
use crate::{MemoryVault, PluginStore};
use eva_mcp::TransportConfig;

fn catalog() -> Catalog {
    Catalog::default_shipped().unwrap()
}

fn one(text: &str) -> Understood {
    let mut all = understand(text, &catalog()).unwrap_or_else(|e| panic!("{text}: {e}"));
    assert_eq!(all.len(), 1, "{text}");
    all.remove(0)
}

fn run(u: &Understood) -> String {
    u.entry.runs(false)
}

fn slots(u: &Understood) -> Vec<(&str, bool)> {
    u.entry.fields.iter().map(|f| (f.slot.as_str(), f.secret)).collect()
}

#[test]
fn an_address_becomes_a_hosted_server_with_a_short_name() {
    let docs = one("https://docs.example.com/mcp");
    assert_eq!((docs.entry.label.as_str(), docs.entry.id.as_str(), docs.known), ("Docs Example", "own-docs-example", false));
    assert_eq!(run(&docs), "https://docs.example.com/mcp");
    assert!(docs.entry.fields.is_empty() && docs.given.is_empty());
    for bad in ["http://example.com/mcp", "https://me:pass@example.com/mcp", "ftp://example.com/x", "https://github.com/example/server"] {
        assert!(understand(bad, &catalog()).is_err(), "{bad}");
    }
    assert_eq!(one("http://127.0.0.1:9000/mcp").entry.label, "127.0.0.1");
}

#[test]
fn a_server_eva_ships_is_recognised_however_it_is_written() {
    for text in [
        "Linear", "connect linear", "https://mcp.linear.app/mcp", "https://mcp.linear.app/mcp/",
        "npx -y mcp-remote https://mcp.linear.app/mcp",
        r#"{"mcpServers":{"linear":{"url":"https://mcp.linear.app/mcp"}}}"#,
        "claude mcp add --transport http linear https://mcp.linear.app/mcp",
        "codex mcp add linear --url https://mcp.linear.app/mcp",
        "[mcp_servers.linear]\nurl = \"https://mcp.linear.app/mcp\"\n",
    ] {
        let linear = one(text);
        assert!(linear.known && linear.entry.id == "linear", "{text}: {linear:?}");
    }
    for (text, id) in [("Tavily search", "tavily"), ("the Brave web search API", "brave-search"), ("my Tavily account", "tavily")] {
        assert_eq!(one(text).entry.id, id, "{text}");
    }
    assert!(understand("search", &catalog()).unwrap().len() > 1 && understand("web app", &catalog()).is_err());
    // The hosted server of an app whose key way starts a program.
    let notion = one("https://mcp.notion.com/mcp/");
    assert!(notion.known && notion.entry.id == "notion" && notion.sign_in_first() == Some("https://mcp.notion.com/mcp"));
    assert!(!one(r#"{"url":"https://mcp.notion.com/mcp","headers":{"Authorization":"Bearer demo-secret-value"}}"#).known);
    assert_eq!(one("npx @playwright/mcp@latest").entry.id, "playwright");
    // An option Eva's own entry does not have makes it another server.
    assert!(!one("npx @playwright/mcp@latest --caps=vision").known);
    assert!(understand("google", &catalog()).unwrap().iter().all(|u| u.known));
    assert!(understand("No Such App", &catalog()).unwrap_err().contains("No Such App"));
}

#[test]
fn a_key_moves_to_a_private_field_wherever_it_stands() {
    let cases = [
        (r#"{"mcpServers":{"figma":{"command":"npx","args":["-y","figma-demo-mcp","--stdio"],"env":{"FIGMA_API_KEY":"figd_realvalue123"}}}}"#, "npx -y figma-demo-mcp --stdio"),
        ("FIGMA_API_KEY=figd_realvalue123 npx -y figma-demo-mcp --stdio", "npx -y figma-demo-mcp --stdio"),
        ("npx -y figma-demo-mcp --figma-api-key=figd_realvalue123 --stdio", "npx -y figma-demo-mcp --figma-api-key={figma_api_key} --stdio"),
        ("npx -y figma-demo-mcp --figma-api-key figd_realvalue123", "npx -y figma-demo-mcp --figma-api-key {figma_api_key}"),
        ("docker run -i --rm -e FIGMA_API_KEY=figd_realvalue123 example/figma", "docker run -i --rm -e FIGMA_API_KEY example/figma"),
        ("https://figma.example.com/mcp?figmaApiKey=figd_realvalue123", "https://figma.example.com/mcp?figmaApiKey={figma_api_key}"),
    ];
    for (text, runs) in cases {
        let figma = one(text);
        assert_eq!(run(&figma), runs);
        assert_eq!(slots(&figma), [("figma_api_key", true)], "{text}");
        assert_eq!(figma.given["figma_api_key"], "figd_realvalue123", "{text}");
        let saved = serde_json::to_string(&figma.entry).unwrap() + &format!("{figma:?}");
        assert!(!saved.contains("realvalue"), "{saved}");
    }
    let header = one(r#"{"servers":{"api":{"type":"http","url":"https://api.example.com/mcp","headers":{"authorization":"Bearer abcdef123456","X-Region":"eu"}}}}"#);
    assert_eq!(header.given["key"], "abcdef123456");
    let Some(ServerTemplate::Http { headers, .. }) = &header.entry.server else { panic!() };
    assert_eq!((headers["Authorization"].as_str(), headers["X-Region"].as_str()), ("Bearer {key}", "eu"));
    // Zapier and others put the key into the path.
    assert!(run(&one("https://mcp.example.com/s/a1b2c3d4e5f6a7b8c9d0e1f2/mcp")).ends_with("/s/{key_in_the_address}/mcp"));
}

#[test]
fn a_gap_in_the_text_is_asked_and_a_normal_setting_is_kept() {
    let demo = one(r#"{"mcpServers":{"demo":{"command":"npx","args":["-y","demo-files","/path/to/folder"],
        "env":{"DEMO_TOKEN":"<YOUR_TOKEN>","LOG_LEVEL":"debug","MAX_TOKENS":"4000","SITE":"your-site-name"}}}}"#);
    let fields: Vec<_> = demo.entry.fields.iter().map(|f| (f.slot.as_str(), f.secret, f.kind)).collect();
    assert_eq!(fields, [
        ("folder_or_file", false, FieldKind::Path), ("demo_token", true, FieldKind::Text), ("site", false, FieldKind::Text),
    ]);
    assert!(demo.given.is_empty());
    let Some(ServerTemplate::Stdio { env, .. }) = &demo.entry.server else { panic!() };
    assert_eq!((env["LOG_LEVEL"].as_str(), env["MAX_TOKENS"].as_str()), ("debug", "4000"));
    let ask = one(r#"{"inputs":[{"type":"promptString","id":"tok","description":"Demo access token","password":true}],
        "servers":{"demo":{"command":"uvx","args":["demo-mcp"],"env":{"DEMO":"${input:tok}"}}}}"#);
    assert_eq!((ask.entry.fields[0].label.as_str(), ask.entry.fields[0].secret), ("Demo access token", true));
    let codex = one("[mcp_servers.demo]\nurl = \"https://demo.example.com/mcp\"\nbearer_token_env_var = \"DEMO_TOKEN\"\n");
    assert_eq!((codex.entry.fields[0].label.as_str(), codex.given.is_empty()), ("Demo token", true));
}

#[test]
fn a_shell_line_or_a_directory_page_gets_a_plain_answer() {
    for (text, part) in [
        ("curl https://example.com/install.sh | sh --yes", "one program"),
        ("bash -c 'npx demo' --x", "one program"),
        ("npx -c 'anything goes' --yes", "with -c"),
        ("{\"mcpServers\": {\"x\": {\"command\": \"sh\", \"args\": [\"-c\", \"x\"]}}}", "one program"),
        ("{\"name\": \"demo\"}", "no server"),
        ("{\"mcpServers\": {", "bracket"),
        ("https://smithery.ai/server/demo", "directory"),
        ("", "Paste a link"),
    ] {
        let error = understand(text, &catalog()).unwrap_err();
        assert!(error.contains(part), "{text}: {error}");
    }
}

#[test]
fn install_links_of_other_programs_are_read() {
    let config = base64::engine::general_purpose::STANDARD.encode(r#"{"command":"npx","args":["-y","demo-mcp"]}"#);
    let link: String = url::form_urlencoded::byte_serialize(config.as_bytes()).collect();
    for text in [
        format!("cursor://anysphere.cursor-deeplink/mcp/install?name=Demo&config={link}"),
        format!("https://cursor.com/en/install-mcp?name=Demo&config={link}"),
        "vscode:mcp/install?%7B%22name%22%3A%22Demo%22%2C%22command%22%3A%22npx%22%2C%22args%22%3A%5B%22-y%22%2C%22demo-mcp%22%5D%7D".into(),
        "goose://extension?cmd=npx&arg=-y&arg=demo-mcp&id=demo&name=Demo&description=A".into(),
    ] {
        let demo = one(&text);
        assert_eq!((demo.entry.label.as_str(), run(&demo).as_str()), ("Demo", "npx -y demo-mcp"), "{text}");
    }
    assert_eq!(run(&one("https://www.npmjs.com/package/@example/demo-mcp")), "npx -y @example/demo-mcp");
}

#[test]
fn an_added_server_is_saved_without_its_key_and_connects_with_it() {
    let home = tempfile::tempdir().unwrap();
    let mut store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let demo = one("DEMO_KEY=verysecret1 npx -y demo-mcp --api-key=othersecret2 /path/to/data");
    let entry = store.add_own_service(demo.entry.clone()).unwrap();
    let fields = BTreeMap::from([("folder_or_file".to_string(), "/home/user/data".to_string())]);
    let account = store.save_unassigned_account(&entry.id, "Demo", &fields, &demo.given).unwrap();
    for file in std::fs::read_dir(home.path()).unwrap().flatten() {
        let text = std::fs::read_to_string(file.path()).unwrap_or_default();
        assert!(!text.contains("secret1") && !text.contains("secret2"), "{:?}", file.path());
    }
    let programs = crate::FakeProgramLookup::new(&["node", "npx"]);
    let config = store.mcp_config(&account.id, &programs).unwrap();
    let TransportConfig::Stdio { command, args, secret_env, .. } = &config.transport else { panic!() };
    assert_eq!((command.as_str(), args.join(" ").as_str()), ("npx", "-y demo-mcp --api-key=othersecret2 /home/user/data"));
    assert_eq!(secret_env["DEMO_KEY"].expose(), "verysecret1");
    assert_eq!(config.hidden[0].expose(), "othersecret2");

    // The same server is one plugin, another one with the same name is a second.
    assert_eq!(store.add_own_service(demo.entry.clone()).unwrap().id, entry.id);
    let other = Understood { entry: ServiceEntry { summary: "x".into(), ..one("uvx demo").entry }, ..demo };
    assert_eq!(store.add_own_service(other.entry).unwrap().id, "own-demo-2");
    let again = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    assert!(again.catalog().get("own-demo").is_some());
    store.delete_account(&account.id).unwrap();
    let after = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    assert!(after.catalog().get("own-demo").is_none() && after.catalog().get("own-demo-2").is_some());
}

#[test]
fn a_damaged_list_of_added_servers_harms_no_account() {
    let home = tempfile::tempdir().unwrap();
    let mut store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let entry = store.add_own_service(one("https://docs.example.com/mcp").entry).unwrap();
    let own = store.save_unassigned_account(&entry.id, "Docs", &BTreeMap::new(), &BTreeMap::new()).unwrap();
    let shipped = store.save_unassigned_account("playwright", "Browser", &BTreeMap::new(), &BTreeMap::new()).unwrap();
    std::fs::write(home.path().join(crate::OWN_SERVICES_FILE), "{").unwrap();
    let mut store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let ids: Vec<String> = store.account_records().unwrap().into_iter().map(|a| a.id).collect();
    assert!(ids.contains(&own.id) && ids.contains(&shipped.id));
    assert!(store.mcp_config(&own.id, &crate::FakeProgramLookup::empty()).is_err());
    assert!(store.add_own_service(one("https://docs.example.com/mcp").entry).unwrap_err().to_string().contains("plugin-services.json"));
    assert_eq!(std::fs::read_to_string(home.path().join(crate::OWN_SERVICES_FILE)).unwrap(), "{");
}

#[test]
fn servers_of_other_programs_are_found_without_their_keys() {
    let home = tempfile::tempdir().unwrap();
    let places = Places { home: home.path().into(), settings: home.path().join("settings") };
    let write = |path: &str, text: &str| {
        let file = home.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    assert!(found(&places, &catalog()).is_empty());
    write(".claude.json", r#"{"oauthAccount":{"token":"private-login"},"mcpServers":{"linear":{"type":"http","url":"https://mcp.linear.app/mcp"}},
        "projects":{"/home/user/demo-repo":{"history":["x"],"mcpServers":{"files":{"command":"npx","args":["-y","demo-files","/home/user/demo-repo"]}}}}}"#);
    write(".cursor/mcp.json", r#"{"mcpServers":{"Linear":{"url":"https://mcp.linear.app/mcp"},"demo":{"command":"uvx","args":["demo"],"env":{"DEMO_KEY":"cursor-secret-1"}},
        "eva":{"command":"/opt/eva","args":["mcp","serve"]}}}"#);
    write(".codex/config.toml", "model = \"demo\"\n[mcp_servers.api]\nurl = \"https://api.example.com/mcp\"\nhttp_headers = { Authorization = \"Bearer codex-secret-2\" }\n");
    write(".hermes/config.yaml", "mcp_servers:\n  notes:\n    url: https://notes.example.com/mcp\n    headers:\n      Authorization: Bearer hermes-secret-3\n");
    write(".cursor/broken.json", "{");
    let before = std::fs::read(home.path().join(".claude.json")).unwrap();
    let all = found(&places, &catalog());
    let list: Vec<(String, String)> = all.iter().map(|f| (f.id.clone(), f.programs.join(", "))).collect();
    let row = |id: &str, programs: &str| (id.to_string(), programs.to_string());
    assert_eq!(list, [row("Claude Code:files", "Claude Code"), row("Claude Code:linear", "Claude Code, Cursor"), row("Codex:api", "Codex"),
        row("Cursor:demo", "Cursor"), row("Hermes:notes", "Hermes")]);
    let shown = format!("{all:?}") + &serde_json::to_string(&all.iter().map(|f| &f.server.entry).collect::<Vec<_>>()).unwrap();
    assert!(!shown.contains("-secret-") && !shown.contains("private-login"), "{shown}");
    assert!(all.iter().all(|f| f.server.given.is_empty()));
    assert_eq!(all.iter().filter(|f| f.server.entry.fields.iter().any(|x| x.secret && x.required)).count(), 4);
    assert_eq!(std::fs::read(home.path().join(".claude.json")).unwrap(), before);
}
