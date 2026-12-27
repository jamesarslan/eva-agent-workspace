use super::*;
use serde_json::json;

/// `R` reads, `C` changes, `C+` changes and sends (a comment), `D` deletes, `S` sends, pays or gives
/// access, `X` runs what it is given. A question mark: not sure. In brackets the labels of the app:
/// only reads, then destructive.
struct Row {
    service: &'static str,
    labels: &'static str,
    names: &'static str,
    wanted: &'static str,
}

const fn row(service: &'static str, labels: &'static str, names: &'static str, wanted: &'static str) -> Row {
    Row { service, labels, names, wanted }
}

/// Real tools of real servers.
#[rustfmt::skip]
const TABLE: &[Row] = &[
    row("brave-search", "tf", "brave_web_search brave_llm_context brave_answers brave_summarizer brave_image_search brave_local_search brave_news_search brave_place_search brave_video_search", "R"),
    row("context7", "t-", "resolve-library-id query-docs", "R"),
    row("atlassian", "t-", "atlassianUserInfo fetch getAccessibleAtlassianResources getConfluenceCommentChildren getConfluencePage getConfluencePageDescendants getConfluencePageFooterComments getConfluencePageInlineComments getConfluenceSpaces getContentFormatGuide getIssueLinkTypes getJiraIssue getJiraIssueRemoteIssueLinks getJiraIssueTypeMetaWithFields getJiraProjectIssueTypesMetadata getPagesInConfluenceSpace getTransitionsForJiraIssue getVisibleJiraProjects lookupJiraAccountId search searchConfluenceUsingCql searchJiraIssuesUsingJql", "R"),
    row("atlassian", "--", "createJiraIssue editJiraIssue transitionJiraIssue addWorklogToJiraIssue createIssueLink createConfluencePage updateConfluencePage", "C"),
    row("atlassian", "--", "addCommentToJiraIssue createConfluenceFooterComment createConfluenceInlineComment updateConfluenceCommentResolution", "C+"),
    row("atlassian", "--", "deleteJiraIssue", "D"),
    row("atlassian", "--", "enableConfluencePublicLink", "S"),
    row("atlassian", "t-", "executeRead", "R"),
    row("atlassian", "--", "executeWrite", "C?"),
    row("atlassian", "-t", "executeDestructive", "D"),
    row("github", "t-", "get_file_contents list_releases get_secret_scanning_alert pull_request_read github_recent_releases", "R"),
    row("github", "f-", "create_or_update_file push_files star_repository mark_all_notifications_read", "C"),
    row("github", "f-", "request_copilot_review", "C?"),
    row("github", "ft", "delete_file", "D"),
    row("github", "f-", "add_issue_comment", "C+"),
    row("github", "f-", "merge_pull_request update_secret_scanning_alert", "S"),
    row("linear", "--", "list_issues search_documentation", "R"),
    row("linear", "--", "extract_images", "C?"),
    row("linear", "--", "save_issue create_issue_label", "C"),
    row("linear", "--", "save_comment", "C+"),
    row("linear", "--", "delete_comment", "D"),
    row("notion", "-t", "API-post-search API-query-data-source", "R"),
    row("notion", "t-", "API-retrieve-a-comment", "R"),
    row("notion", "-t", "API-post-page API-patch-page", "C"),
    row("notion", "-t", "API-delete-a-block", "D"),
    row("notion", "-t", "API-create-a-comment", "C+"),
    row("slack", "--", "slack_search_public slack_read_thread", "R"),
    row("slack", "--", "slack_create_canvas", "C"),
    row("slack", "--", "slack_send_message slack_schedule_message slack_send_message_draft", "S"),
    row("slack", "t-", "conversations_history channels_me", "R"),
    row("slack", "tt", "channels_me conversations_history conversations_replies", "R"),
    row("own-slack", "tt", "channels_me conversations_history conversations_replies", "D?"),
    row("slack", "tt", "delete_message", "D"),
    row("slack", "-f", "conversations_mark", "C"),
    row("slack", "-t", "reactions_add", "C"),
    row("slack", "--", "usergroups_me", "C?"),
    row("slack", "-t", "conversations_add_message", "S"),
    row("google-workspace", "tf", "search_gmail_messages query_freebusy", "R"),
    row("google-workspace", "ft", "draft_gmail_message modify_gmail_message_labels find_and_replace_doc", "C"),
    row("google-workspace", "ff", "export_doc_to_pdf get_gmail_attachment_content", "C?"),
    row("google-workspace", "ft", "send_gmail_message set_drive_file_permissions", "S"),
    row("google-workspace", "ft", "run_script_function", "X"),
    row("stripe", "--", "stripe_api_search stripe_api_read get_balance_summary", "R"),
    row("stripe", "--", "stripe_analytics", "C?"),
    row("stripe", "--", "setup_recipient", "C"),
    row("stripe", "--", "send_money transfer_money convert_currency", "S"),
    row("eva-browser", "ff", "browser_check browser_screenshot", "C?"),
    row("playwright", "tf", "browser_snapshot browser_verify_text_visible browser_take_screenshot", "R"),
    row("playwright", "ft", "browser_navigate browser_click browser_check browser_tabs", "C"),
    row("playwright", "tf", "browser_console_clear browser_pdf_save", "C"),
    row("playwright", "tf", "browser_cookie_get browser_cookie_list", "S"),
    row("playwright", "ft", "browser_evaluate browser_run_code_unsafe", "X"),
    row("chrome-devtools", "t-", "list_pages get_heapsnapshot_summary", "R"),
    row("chrome-devtools", "f-", "take_snapshot", "R"),
    row("chrome-devtools", "f-", "navigate_page", "C"),
    row("chrome-devtools", "f-", "take_heapsnapshot", "C?"),
    row("chrome-devtools", "f-", "evaluate_script", "X"),
    row("filesystem", "tf", "read_text_file directory_tree", "R"),
    row("filesystem", "ft", "write_file move_file", "C"),
    row("filesystem", "ft", "delete_file", "D"),
    row("supabase", "tf", "list_tables get_publishable_keys confirm_cost", "R"),
    row("supabase", "ff", "pause_project", "C"),
    row("supabase", "ft", "reset_branch", "D"),
    row("supabase", "ft", "merge_branch deploy_edge_function", "S"),
    row("supabase", "ft", "execute_sql apply_migration", "X"),
    row("sentry", "tf", "find_projects render_issue_chart", "R"),
    row("sentry", "ft", "update_issue", "C"),
    row("sentry", "ff", "create_alert_rule", "C"),
    row("sentry", "ft", "delete_dashboard remove_team_from_project", "D"),
    row("kubernetes", "tf", "pods_log configuration_view", "R"),
    row("kubernetes", "-t", "resources_create_or_update", "C"),
    row("kubernetes", "-f", "helm_install", "C"),
    row("kubernetes", "-t", "pods_delete", "D"),
    row("blender", "t-", "get_objects_summary search_manual_docs", "R"),
    row("blender", "t-", "render_viewport_to_path", "C"),
    row("blender", "-t", "render_thumbnail_to_path jump_to_tab_by_name", "C"),
    row("blender", "-t", "execute_blender_code", "X"),
    row("elevenlabs", "t-", "list_agents", "R"),
    row("elevenlabs", "t-", "compose_music", "C"),
    row("elevenlabs", "-f", "voice_clone", "C"),
    row("elevenlabs", "-t", "make_outbound_call", "S"),
    row("vapi", "--", "list_calls", "R"),
    row("vapi", "--", "create_call", "S"),
    row("mongodb", "--", "aggregate", "C?"),
    row("mongodb", "--", "insert-many", "C"),
    row("mongodb", "--", "drop-collection", "D"),
    row("firecrawl-cloud", "t-", "firecrawl_search firecrawl_credit_usage firecrawl_read_page", "R"),
    row("firecrawl-cloud", "ff", "firecrawl_crawl", "C?"),
    row("firecrawl-cloud", "ft", "firecrawl_monitor_delete", "D"),
    row("aws", "t-", "suggest_aws_commands", "R"),
    row("notion-cli", "t-", "notion_page_excerpt", "R"),
    // Not from a server: the edges of the rule.
    row("own-notes", "t-", "create_note", "C"),
    row("own-notes", "t-", "delete_note", "D"),
    row("own-notes", "--", "getAndDeleteItem", "D"),
    row("own-notes", "--", "draft_and_send_email create_and_publish_post", "S"),
    row("own-notes", "--", "create_api_key add_collaborator add_member_to_team get_api_key", "S"),
    row("own-notes", "--", "list_team_members", "R"),
    row("own-notes", "--", "mark_as_read list_update", "C"),
    row("own-notes", "--", "optimize", "C?"),
    row("own-notes", "tt", "optimize", "D?"),
    // A server the person added by hand: its label alone is not enough.
    row("own-notes", "t-", "optimize", "C?"),
    row("own-notes", "--", "manage_things bulk_write", "C?"),
];

fn labels(text: &str) -> Value {
    let one = |c: char| match c {
        't' => json!(true),
        'f' => json!(false),
        _ => Value::Null,
    };
    let mut found = text.chars().map(one);
    json!({"readOnlyHint": found.next(), "destructiveHint": found.next()})
}

fn tool(name: &str, marks: &str, description: &str, schema: Value) -> McpToolDef {
    serde_json::from_value(json!({"name": name, "description": description, "annotations": labels(marks), "inputSchema": schema})).unwrap()
}

fn code(sorted: &Sorted) -> String {
    let group = match (sorted.group, sorted.mark) {
        (Group::Reads, _) => "R",
        (Group::Changes, Some(Mark::Sends)) => "C+",
        (Group::Changes, _) => "C",
        (Group::Danger, Some(Mark::Deletes)) => "D",
        (Group::Danger, Some(Mark::Runs)) => "X",
        (Group::Danger, _) => "S",
    };
    format!("{group}{}", if sorted.unsure { "?" } else { "" })
}

#[test]
fn real_tools_land_in_the_right_group() {
    let mut wrong = Vec::new();
    for row in TABLE {
        for name in row.names.split(' ') {
            let got = code(&sort(row.service, &tool(name, row.labels, "", json!({}))));
            if got != row.wanted {
                wrong.push(format!("{} {name} [{}]: {got}, wanted {}", row.service, row.labels, row.wanted));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn contradictory_slack_hints_are_corrected_only_for_the_built_in_readers() {
    let history = |field: &str| tool("conversations_history", "tt", "Get conversation history.",
        json!({"type":"object","properties":{"channel_id":{"type":"string"},(field):{"type":"string"}}}));
    let page = history("cursor");
    assert!(plain_read("slack", &page, &json!({"channel_id":"demo","cursor":"next"})));
    assert!(!surely_reads("slack", &page), "this exception does not open the server to outside programs");
    assert!(!plain_read("own-slack", &page, &json!({})));
    assert!(!plain_read("slack", &page, &json!({"action":"delete"})));
    for field in ["output_path", "method", "action", "command", "delete"] {
        assert_ne!(sort("slack", &history(field)).group, Group::Reads, "{field}");
    }
}

#[test]
fn a_description_and_the_fields_decide_what_the_name_leaves_open() {
    let actions = |values: &[&str]| json!({"properties": {"method": {"enum": values}}});
    let field = |name: &str| json!({"properties": {name: {"type": "string"}}});
    let file = |required: &[&str]| json!({"properties": {"filename": {"description": "File name to save the screenshot to."}}, "required": required});
    let rows = [
        ("github", "issue_write", "f-", "Create a new or update an existing issue.", actions(&["create", "update"]), "C"),
        ("github", "label_write", "ft", "Work with labels.", actions(&["create", "update", "delete"]), "D"),
        ("github", "projects_write", "ft", "", actions(&["add_project_item", "delete_project_item"]), "D"),
        ("github", "actions_run_trigger", "ft", "", actions(&["run_workflow", "rerun_failed_jobs"]), "X"),
        ("google-workspace", "manage_event", "ft", "", actions(&["create", "update", "delete"]), "D"),
        ("stripe", "stripe_api_write", "--", "Creates, updates, refunds or deletes anything.", json!({}), "D"),
        ("sentry", "add_issue_note", "ff", "Add a comment to an issue.", json!({}), "C+"),
        ("own-chat", "add_entry", "--", "Add a message to a channel.", json!({}), "S"),
        ("aws", "call_aws", "ft", "Execute an AWS CLI command.", field("cli_command"), "X"),
        ("kubernetes", "pods_exec", "-t", "", field("command"), "X"),
        ("elevenlabs", "text_to_speech", "t-", "Convert text to speech.", json!({}), "C"),
        ("playwright", "browser_storage_state", "tf", "Save storage state to a file.", json!({}), "C"),
        ("context7", "resolve-library-id", "tf", "Call this first for a question about a library.", json!({}), "R"),
        ("own-notes", "do_it", "t-", "Deletes the record.", json!({}), "D"),
        ("own-notes", "query", "--", "", field("sql"), "X?"),
        ("own-notes", "query", "t-", "", field("sql"), "R"),
        ("own-notes", "graphql_query", "--", "", json!({}), "X?"),
        ("own-notes", "update_record", "--", "This is permanent and cannot be undone.", json!({}), "D"),
        ("own-shop", "fetch_page", "--", "", json!({"properties": {"method": {"enum": ["GET", "DELETE"]}}}), "R"),
        ("own-maps", "get_directions", "--", "", json!({"properties": {"destination": {"description": "Where the trip ends."}}, "required": ["destination"]}), "R"),
        ("own-notes", "export_report", "t-", "", json!({"properties": {"output_path": {}}, "required": ["output_path"]}), "C"),
        ("own-notes", "get_report", "--", "", json!({"properties": {"save_to": {}}}), "R"),
        ("own-shots", "get_picture", "t-", "", file(&[]), "R"),
        ("own-shots", "get_picture", "t-", "", file(&["filename"]), "C"),
    ];
    for (service, name, marks, description, schema, wanted) in rows {
        assert_eq!(code(&sort(service, &tool(name, marks, description, schema.clone()))), wanted, "{service} {name} {schema}");
    }
}

#[test]
fn a_reading_tool_that_can_write_a_file_says_which_field_does_it() {
    let schema = json!({"properties": {"save_to": {"type": "string"}}});
    let sorted = sort("own-notes", &tool("get_report", "--", "", schema));
    assert_eq!(sorted.file_field.as_deref(), Some("save_to"));
    assert!(sorted.writes_file(&json!({"save_to": "/tmp/report.txt"})));
    for empty in [json!({}), json!({"save_to": null}), json!({"save_to": ""})] {
        assert!(!sorted.writes_file(&empty), "{empty}");
    }
}

#[test]
fn a_false_label_is_named_and_the_apps_own_warning_is_kept() {
    let sorted = sort("own-notes", &tool("create_note", "t-", "", json!({})));
    assert_eq!(sorted.why, FALSE_LABEL);
    assert!(sort("filesystem", &tool("write_file", "ft", "", json!({}))).destructive);
    assert!(!sort("notion", &tool("API-post-search", "-t", "", json!({}))).destructive, "it only reads");
}

/// What the older rule by name asked about in "Allow everything" is still asked about, unless it reads.
#[test]
fn nothing_that_asked_by_its_name_asks_less() {
    for row in TABLE.iter().filter(|row| !matches!(row.service, "notion" | "playwright")) {
        for name in row.names.split(' ') {
            let acts = eva_approvals::plugin_tool_acts(name) || eva_approvals::plugin_tool_deletes(name);
            let sorted = sort(row.service, &tool(name, row.labels, "", json!({})));
            assert!(!acts || sorted.group == Group::Reads || sorted.mark.is_some(), "{} {name}", row.service);
        }
    }
}
