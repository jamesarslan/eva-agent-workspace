//! The check of `eva_agent::secrets` for a call of Eva's own tools, with the values that this Eva
//! keeps and the setting of the person.
use crate::db::EvaDb;
use crate::secrets::{read_secrets_config, SecretsMode};
#[cfg(test)]
use eva_agent::secrets::spans;
use eva_agent::secrets::{any_text, holds_sure_value, kept_values, lock_ranges};
use serde_json::Value;

/// Whether a tool call would carry the real value of a key: one that Eva keeps, or one of a sure
/// form. Taking a value out of a file is no reason to ask.
pub(crate) fn in_call(db: &EvaDb, tool: &str, arguments: &Value) -> bool {
    let secrets = read_secrets_config(db);
    // Only commands get the value back in place of its lock. Everywhere else a lock stays a lock.
    let locks = tool == "run_command" && secrets.restore_in_tools && secrets.mode != SecretsMode::Off;
    let kept = kept_values(&db.data_dir());
    any_text(arguments, &|text| {
        locks && !lock_ranges(text).is_empty()
            || db.secrets_vault.holds_value(text)
            || kept.iter().any(|value| text.contains(value.as_str()))
            || holds_sure_value(text)
    })
}

/// The same for a text that a request shows, such as the lines of a question.
pub(crate) fn in_text(db: &EvaDb, text: &str) -> bool {
    in_call(db, "", &Value::String(text.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Made up here, so that no scanner takes this file for one that holds a key.
    fn key(start: &str) -> String {
        format!("{start}{}", "q7Rk2mVx9TbLz4Wc8NpJs5Hd3FyGa6")
    }

    const WORDS: &[&str] = &[
        "import os\nkey = os.environ.get('GEMINI_API_KEY')\nprint('GEMINI_API_KEY:', os.environ.get('GEMINI_API_KEY'))",
        "print(\"GEMINI_API_KEY:\", bool(os.environ.get(\"GEMINI_API_KEY\")))",
        "client = genai.Client(api_key=os.environ[\"GEMINI_API_KEY\"])",
        "client = genai.Client(api_key=os.getenv('GEMINI_API_KEY'))",
        "client = genai.Client(api_key=api_key)",
        "const client = new Client({ api_key: process.env.GEMINI_API_KEY });",
        "def connect(password: str, api_key: Optional[str] = None):",
        "headers = {'Authorization': f'Bearer {access_token}'}\naccess_token = response.json()['access_token']",
        "GEMINI_API_KEY=$GEMINI_API_KEY python3 run.py",
        "export GEMINI_API_KEY=\"your-api-key\"",
        "GEMINI_API_KEY=your_key_here",
        "api_key = \"YOUR_API_KEY\"",
        "api_key: <your api key>",
        "password=",
        "parser.add_argument('--password', help='The password')",
        "raise SystemExit('Set GEMINI_API_KEY first')",
        "password = getpass.getpass()",
        "db_password = settings.database_password",
        "client_secret = config['client_secret']",
        "print(f\"api_key: {key[:4]}...\")",
        "export OPENAI_API_KEY=sk-xxxxxxxxxxxxxxxxxxxxxxxx",
    ];

    #[test]
    fn words_about_a_key_are_no_key() {
        for text in WORDS {
            assert!(!holds_sure_value(text), "{text}");
            let shown = spans(text).iter().map(|s| &text[s.start..s.end]).collect::<Vec<_>>();
            assert!(shown.is_empty() || text.contains("sk-xxxx"), "{text}: {shown:?}");
        }
    }

    #[test]
    fn a_real_looking_key_is_one_wherever_it_stands() {
        for text in [
            key("AIza"),
            format!("GEMINI_API_KEY={}", key("AIza")),
            format!("client = Client(api_key=\"{}\")", key("sk-")),
            format!("curl -H 'Authorization: Bearer {}' https://example.com", key("ghp_")),
            format!("api_key = '{}'", key("")),
            format!("{{\"client_secret\": \"{}\"}}", key("")),
            format!("print('api_key:', '{}')", key("hf_")),
            format!("postgres://demo:{}@db.example.com/demo", key("")),
            format!("-----BEGIN {0}-----\n{1}\n{2}\n-----END {0}-----", "PRIVATE KEY", key("MII"), key("")),
        ] {
            assert!(holds_sure_value(&text), "{text}");
            assert!(!spans(&text).is_empty(), "{text}");
        }
    }

    #[test]
    fn a_short_password_is_hidden_but_asks_nothing() {
        for text in ["password=swordfish", "password: 'hunter2'", "PGPASSWORD=demo1234 psql", "DB_PASSWORD=correct_horse"] {
            assert!(!spans(text).is_empty(), "{text}");
            assert!(!holds_sure_value(text), "{text}");
        }
    }

    #[test]
    fn a_call_counts_only_when_a_real_value_travels_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let kept = "demo-value-in-the-key-store";
        std::fs::write(dir.path().join("secrets.env"), format!("# keys\nDEMO_KEY=\"{kept}\"\nSHORT=abc\n")).unwrap();
        let typed = db.secrets_vault.obfuscate_if_enabled(&db, "My password: 'quiet-otter-9'");
        assert_eq!(typed.detections.len(), 1, "{typed:?}");
        let lock = typed.detections[0].placeholder.clone();
        let write = |text: &str| in_call(&db, "write_file", &json!({"path": "run.py", "content": text}));
        let run = |text: &str| in_call(&db, "run_command", &json!({"program": "bash", "args": ["-c", text]}));

        for text in WORDS {
            assert!(!write(text) && !run(text), "{text}");
        }
        assert!(write(&format!("KEY = '{kept}'")) && run(&format!("curl -H 'X-Key: {kept}' https://example.com")));
        assert!(write("KEY = 'quiet-otter-9'") && run("echo quiet-otter-9"), "a value typed in this chat");
        assert!(write(&format!("KEY = '{}'", key("sk-"))) && run(&format!("export K={}", key("ghp_"))));
        assert!(!write("the letters abc"), "a short value would match by chance");
        // A lock is the value itself only where Eva puts the value back.
        assert!(!write(&format!("KEY = '{lock}'")) && run(&format!("curl -u demo:{lock} https://example.com")));
        let secrets = |mode, restore_in_tools| {
            crate::secrets::write_secrets_config(&db, &crate::secrets::SecretsConfig { mode, restore_in_tools }).unwrap();
            run(&format!("echo {lock}"))
        };
        assert!(!secrets(SecretsMode::Auto, false) && !secrets(SecretsMode::Off, true) && secrets(SecretsMode::On, true));
        // Taking a key out of a file must not ask.
        let edit = |old: &str, new: &str| in_call(&db, "edit_file", &json!({"path": "a.py", "edits": [{"old_text": old, "new_text": new}]}));
        assert!(!edit(&key("sk-"), "os.environ['DEMO_KEY']") && edit("os.environ['DEMO_KEY']", &key("sk-")));
    }

    #[test]
    fn a_program_reaches_the_model_unharmed() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        for text in WORDS.iter().filter(|text| !text.contains("sk-xxxx")) {
            assert_eq!(db.secrets_vault.scrub_output(text), *text);
        }
        for (text, hidden) in [
            ("DB_PASSWORD=correct_horse", "correct_horse"),
            ("password: 'hunter2'", "hunter2"),
            ("{\"api_key\": \"abcd1234efgh\"}", "abcd1234efgh"),
        ] {
            assert!(!db.secrets_vault.scrub_output(text).contains(hidden), "{text}");
        }
        let shown = db.secrets_vault.scrub_output(&format!("GEMINI_API_KEY={}", key("AIza")));
        assert_eq!(shown, "GEMINI_API_KEY=[REDACTED]");
        // What Eva remembers for good keeps the broad check.
        assert!(db.secrets_vault.unsafe_for_memory(WORDS[0]));
    }
}
