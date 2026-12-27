//! Programs that act somewhere else: with a sign-in, on other apps, on a database, on other
//! computers. "Smart" runs every command no rule marks, so each of them needs a rule here.
use super::{first_sub, has_flag, mentions_drop, operands, push_once, reason, Ctx, Finding, Place, Word};

/// Programs that act with a sign-in. What they do is known by its verb.
const SIGNED_IN: &[&str] = &[
    "pulumi", "cdk", "sam", "serverless", "sls", "aws", "gcloud", "az", "doctl", "heroku", "fly", "flyctl", "vercel", "netlify",
    "firebase", "wrangler", "railway", "supabase", "gsutil", "bq", "rclone", "glab", "stripe", "twilio", "shopify", "hf",
    "huggingface-cli", "sentry-cli", "databricks", "eas", "modal", "replicate", "kaggle", "wandb", "oci", "ibmcloud", "hcloud",
    "linode-cli", "scw", "pscale", "turso", "neonctl", "confluent", "circleci", "jira", "acli", "linear", "auth0", "okta", "vault",
    "op", "bw", "lpass", "doppler", "infisical", "surge", "render", "cloudflared", "ngrok", "tailscale", "twine",
];

/// Verbs that only look.
const LOOKS: &[&str] = &[
    "list", "ls", "lsd", "lsl", "lsf", "lsjson", "listremotes", "describe", "get", "view", "show", "status", "info", "version", "help", "whoami", "search", "logs",
    "log", "tail", "diff", "explain", "validate", "lint", "plan", "preview", "synth", "checks", "watch", "head", "read", "cat", "stat",
    "du", "size", "history", "query", "scan", "check", "tree", "about", "wait", "releases", "regions", "outputs", "whois", "ps", "calls",
];

/// Verbs that change something.
const CHANGES: &[&str] = &[
    "create", "deploy", "put", "update", "cp", "mv", "sync", "publish", "up", "apply", "set", "release", "scale", "restart", "invoke",
    "upload", "push", "attach", "detach", "start", "stop", "reboot", "modify", "import", "promote", "rollback", "cancel", "write", "add",
    "enable", "disable", "login", "refresh", "bootstrap", "submit", "run", "send", "edit", "copy", "move", "link", "init",
];

/// Verbs that delete.
const DELETES: &[&str] = &["delete", "destroy", "remove", "rm", "terminate", "purge", "deletefile", "rmdir", "drop", "wipe"];

/// Programs that send mail or messages.
const SENDS: &[&str] = &[
    "mail", "mailx", "sendmail", "mutt", "neomutt", "msmtp", "swaks", "telegram-send", "signal-cli", "imsg", "wa", "himalaya",
];

/// Coding agents that would work here with their own rules.
const AGENTS: &[&str] = &[
    "claude", "codex", "omp", "gemini", "opencode", "aider", "goose", "droid", "amp", "cursor-agent", "crush", "qwen", "kimi", "agy",
    "copilot", "freehand", "wb",
];

/// Whether the program only says what it is.
fn only_info(args: &[&Word]) -> bool {
    args.iter().any(|w| matches!(w.text.as_str(), "--help" | "-h" | "--version" | "-V"))
}

/// The verb in one word of a command: `list` in `projects:list` and in `list-buckets`.
fn verb(word: &str) -> &str {
    let last = word.rsplit(':').next().unwrap_or(word);
    last.split('-').next().unwrap_or(last)
}

/// Judges the programs of this file. `false` when the program is none of them.
pub(super) fn judge(p: &str, args: &[&Word], piped_in: bool, ctx: &Ctx, f: &mut Vec<Finding>) -> bool {
    if prints_key(p, args) {
        push_once(f, Finding::ask(reason::PRINTS_KEY));
        return true;
    }
    let ops = operands(args);
    let first = ops.first().map(|w| w.text.as_str());
    if signs_out(p, &ops) && !only_info(args) {
        push_once(f, Finding::ask(reason::SIGNS_OUT));
        return true;
    }
    match p {
        _ if SENDS.contains(&p) => {
            if !only_info(args) {
                push_once(f, Finding::irreversible(reason::SEND));
            }
        }
        _ if AGENTS.contains(&p) => {
            let looks = only_info(args) || matches!(first, Some("status" | "list" | "doctor" | "logs" | "version"));
            if !looks {
                push_once(f, Finding::ask(reason::OTHER_AGENTS));
            }
        }
        "ngrok" | "cloudflared" | "lt" | "localtunnel" | "bore" if !only_info(args) && first != Some("version") => {
            push_once(f, Finding::ask(reason::SHARES_COMPUTER));
        }
        "tailscale" if matches!(first, Some("serve" | "funnel" | "file")) => push_once(f, Finding::ask(reason::SHARES_COMPUTER)),
        "osascript" | "shortcuts" | "automator" | "cliclick" | "xdotool" | "ydotool" | "wmctrl" => {
            if !only_info(args) && !(p == "shortcuts" && first == Some("list")) {
                push_once(f, Finding::ask(reason::STEERS_APPS));
            }
        }
        "open" | "xdg-open" | "start" => {
            let app = args.iter().any(|w| matches!(w.text.as_str(), "-a" | "-b" | "--args"));
            // A page of this computer, such as the app that is being worked on.
            let here = |w: &Word| !w.dynamic && !w.text.contains('\\') && ["http://", "https://"].iter().any(|start| w.text.starts_with(start)) && super::all_urls_loopback(&[w]);
            if app || ops.iter().any(|w| w.dynamic || w.text.contains(':') && !here(w)) {
                push_once(f, Finding::ask(reason::STEERS_APPS));
            }
        }
        "nc" | "ncat" | "netcat" | "socat" => {
            let here = |w: &&&Word| ["localhost", "127.", "::1"].iter().any(|name| w.text.contains(name));
            if !only_info(args) && !ops.iter().any(|w| here(&w)) {
                push_once(f, Finding::ask(reason::REMOTE));
            }
        }
        "psql" | "mysql" | "mariadb" | "sqlcmd" | "mongosh" | "mongo" | "clickhouse-client" | "clickhouse" | "cockroach" | "redis-cli" => {
            if !only_info(args) && !only_asks_database(p, args, piped_in) {
                push_once(f, Finding::ask(reason::DATABASE_CHANGE));
            }
        }
        "sqlite3" | "duckdb" => {
            if ops.first().is_some_and(|file| !file.is(":memory:") && !matches!(ctx.place(file), Place::Inside(_) | Place::Device))
                && !only_asks_database(p, args, piped_in)
            {
                push_once(f, Finding::ask(reason::DATABASE_CHANGE));
            }
        }
        _ if SIGNED_IN.contains(&p) => judge_signed_in(p, args, f),
        _ => return false,
    }
    true
}

/// Looking is known by its verb. Everything else changes something, as far as Eva can tell.
fn judge_signed_in(p: &str, args: &[&Word], f: &mut Vec<Finding>) {
    let ops = operands(args);
    if only_info(args) || (ops.is_empty() && p != "vercel") {
        return;
    }
    if ops.is_empty() {
        // `vercel` alone puts the folder online.
        push_once(f, Finding::irreversible(reason::DEPLOY));
        return;
    }
    for word in &ops {
        let text = word.text.to_ascii_lowercase();
        let verb = verb(&text);
        if text.split(['-', ':']).any(|part| DELETES.contains(&part)) {
            let infra = matches!(p, "pulumi" | "cdk" | "serverless" | "sls" | "sam");
            let reason = if infra { reason::INFRA_DESTROY } else { reason::DELETE_REMOTE };
            push_once(f, Finding::irreversible(reason));
            return;
        }
        // `gcloud run services list`: the name of a service comes before the verb.
        if LOOKS.contains(&verb) {
            return;
        }
        if CHANGES.contains(&verb) && !(p == "gcloud" && word.is("run")) {
            break;
        }
    }
    push_once(f, match p {
        "stripe" | "twilio" => Finding::irreversible(reason::NETWORK_WRITE),
        "glab" => Finding::ask(reason::CODE_HOST),
        _ => Finding::ask(reason::INFRA),
    });
}

/// The first words of an SQL statement that only asks.
const ASKS: &[&str] = &["select", "show", "explain", "describe", "desc", "\\d", "\\l", "\\conninfo", "\\timing", "\\x", "pragma", "use"];
/// Words that change data wherever they stand in a statement.
const WRITES: &[&str] = &[
    "insert", "update", "delete", "create", "alter", "drop", "truncate", "grant", "revoke", "replace", "merge", "copy", "call", "do", "vacuum",
    "into", "load",
];

/// Whether every statement given on the command line only asks the database something.
fn only_asks_database(p: &str, args: &[&Word], piped_in: bool) -> bool {
    if piped_in || args.iter().any(|w| matches!(w.text.as_str(), "-f" | "--file") || w.text.starts_with("--file=")) {
        return false;
    }
    if p == "redis-cli" {
        let command = operands(args).first().map(|w| w.text.to_ascii_lowercase());
        return matches!(command.as_deref(), Some("get" | "keys" | "scan" | "ping" | "info" | "type" | "ttl" | "exists" | "mget" | "hgetall" | "llen" | "dbsize"));
    }
    if matches!(p, "mongosh" | "mongo") {
        return false;
    }
    if args.iter().any(|w| matches!(w.text.as_str(), "-l" | "--list")) {
        return true;
    }
    let mut given: Vec<&Word> = Vec::new();
    for (i, w) in args.iter().enumerate() {
        match w.text.as_str() {
            "-c" | "-e" | "-q" | "-Q" | "--command" | "--execute" | "--query" => given.extend(args.get(i + 1).copied()),
            text if ["--command=", "--execute=", "--query="].iter().any(|flag| text.starts_with(flag)) => given.push(w),
            _ => {}
        }
    }
    if matches!(p, "sqlite3" | "duckdb") {
        given.extend(operands(args).get(1..).unwrap_or(&[]).iter().copied());
    }
    !given.is_empty() && given.iter().all(|w| !w.dynamic && asks(w.text.rsplit_once("=").filter(|(flag, _)| flag.starts_with("--")).map_or(&w.text, |(_, sql)| sql)))
}

fn asks(sql: &str) -> bool {
    let lower = sql.to_ascii_lowercase();
    !mentions_drop(&lower)
        && lower.split(';').map(str::trim).filter(|s| !s.is_empty()).all(|statement| {
            ASKS.iter().any(|start| statement.starts_with(start))
                && !statement.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|word| WRITES.contains(&word))
        })
}

/// Commands that print a password, a key or a token. They look, but what they show is secret.
fn prints_key(p: &str, args: &[&Word]) -> bool {
    let ops: Vec<String> = operands(args).iter().map(|w| w.text.to_ascii_lowercase()).collect();
    let at = |i: usize| ops.get(i).map(String::as_str).unwrap_or("");
    let has = |word: &str| ops.iter().any(|op| op == word);
    let flag = |name: &str| has_flag(args, name);
    match p {
        "gcloud" => {
            ops.iter().any(|op| op.starts_with("print-") && op.ends_with("-token") || op == "config-helper" || op == "generate-login-token")
                || has("secrets") && has("access")
                || has("keys") && has("create") && has("iam")
        }
        "gh" => at(0) == "auth" && (at(1) == "token" || flag("-t") || flag("--show-token")),
        "glab" => at(0) == "auth" && (flag("-t") || flag("--show-token")) || at(0) == "config" && at(1) == "get" && at(2) == "token",
        "aws" => match (at(0), at(1)) {
            ("secretsmanager", verb) => verb.contains("get-secret-value"),
            ("configure", verb) => matches!(verb, "get" | "export-credentials"),
            ("ecr" | "ecr-public" | "codeartifact", verb) => verb.starts_with("get-") && (verb.contains("password") || verb.contains("token")),
            ("ssm", verb) => verb.starts_with("get-parameter") && flag("--with-decryption"),
            ("sts", verb) => verb.starts_with("assume-role") || verb.starts_with("get-session") || verb.starts_with("get-federation"),
            ("eks", "get-token") | ("rds", "generate-db-auth-token") | ("iam", "create-access-key") => true,
            _ => false,
        },
        "az" => {
            has("get-access-token") || at(0) == "keyvault" && (has("show") || has("download")) && !has("list")
                || has("create-for-rbac") || has("list-publishing-credentials") || has("list-publishing-profiles")
                || has("keys") && has("list") || has("credential") && has("show") || flag("--expose-token")
        }
        "kubectl" | "oc" => {
            let secret = |op: &String| matches!(op.split('/').next(), Some("secret" | "secrets"));
            matches!(first_sub(args, super::KUBE_VALUES).as_deref(), Some("get" | "describe" | "edit")) && ops.iter().any(secret)
                || flag("--raw") && has("config") || has("create") && has("token") || at(0) == "whoami" && flag("-t")
        }
        "op" => !matches!((at(0), at(1)), ("" | "whoami" | "signin" | "signout", _) | ("vault" | "account" | "item", "list" | "ls")),
        "bw" => matches!(at(0), "get" | "export" | "unlock" | "list" | "login"),
        "lpass" => matches!(at(0), "show" | "export"),
        "pass" | "gopass" => !matches!(at(0), "" | "ls" | "list" | "find" | "git" | "version"),
        "vault" => matches!(at(0), "read" | "token" | "login" | "print") || at(0) == "kv" && at(1) == "get",
        "doppler" | "infisical" => matches!(at(0), "secrets" | "run" | "export"),
        "security" => at(0).starts_with("find-") || matches!(at(0), "dump-keychain" | "export"),
        "heroku" => at(0) == "config" || at(0) == "config:get" || at(0) == "auth:token",
        "fly" | "flyctl" => at(0) == "auth" && at(1) == "token" || at(0) == "tokens" && at(1) == "create",
        "vercel" | "netlify" => at(0) == "env" && at(1) == "pull" || at(0) == "env:get" || at(0) == "env:list",
        "railway" => at(0) == "variables",
        "supabase" => has("api-keys"),
        "firebase" => at(0) == "login:ci",
        "doctl" => at(0) == "auth" && at(1) == "token" || has("docker-config"),
        "rclone" => at(0) == "config" && matches!(at(1), "show" | "dump"),
        "hf" => at(0) == "auth" && at(1) == "token",
        "git" => at(0).starts_with("credential") && ops.iter().any(|op| op == "fill" || op == "get"),
        "gpg" | "gpg2" => args.iter().any(|w| w.text.starts_with("--export-secret")),
        "ssh-keygen" => flag("-y"),
        "secret-tool" => at(0) == "lookup",
        "keyring" => at(0) == "get",
        "sops" => flag("-d") || flag("--decrypt") || at(0) == "decrypt",
        "ansible-vault" => matches!(at(0), "view" | "decrypt"),
        "pbpaste" => true,
        _ => p.starts_with("docker-credential-") && at(0) == "get",
    }
}

/// The vendors' own commands that end a sign-in of the person.
fn signs_out(p: &str, ops: &[&Word]) -> bool {
    let at = |i: usize| ops.get(i).map_or("", |w| w.text.as_str());
    match p {
        "gcloud" => at(0) == "auth" && (at(1) == "revoke" || at(1) == "application-default" && at(2) == "revoke"),
        _ if AGENTS.contains(&p) => at(0) == "logout" || matches!(at(0), "auth" | "login") && at(1) == "logout",
        _ => false,
    }
}

/// Git steps next to `reset --hard` that throw away everything not committed.
pub(super) fn discards_all(sub: &str, rest: &[&Word]) -> bool {
    let ops = operands(rest);
    let everything = ops.iter().any(|w| matches!(w.text.as_str(), "." | "*" | ":/"));
    match sub {
        "restore" => everything && !(has_flag(rest, "--staged") && !has_flag(rest, "--worktree")),
        "checkout" => everything || rest.iter().any(|w| w.is("-f") || super::is_option(w, "--force", 3)),
        "switch" => rest.iter().any(|w| w.is("-f") || super::is_option(w, "--force", 4) || super::is_option(w, "--discard-changes", 4)),
        "stash" => ops.first().is_some_and(|w| matches!(w.text.as_str(), "drop" | "clear")),
        _ => false,
    }
}
