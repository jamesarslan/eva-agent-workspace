use super::*;
use serde_json::json;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

const PATH: &str = "/api/local/setup-package";
const LIMIT: u64 = 2 * 1024 * 1024;

pub(super) fn export(api: &dyn PresetApi, file: &Path, json: bool) -> io::Result<ExitCode> {
    let package = match api.get(PATH) {
        Ok(value) if value["format"] == "eva-setup-v1" => value,
        Ok(_) => return emit_error("Update Eva to export your setup.", json, 1),
        Err(e) => return emit_error(&e.user_message(), json, 1),
    };
    let bytes = serde_json::to_vec_pretty(&package)?;
    if bytes.len() as u64 >= LIMIT {
        return emit_error("The setup is too large for a 2 MB package.", json, 1);
    }
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = match options.write(true).create_new(true).open(file) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return emit_error("That file already exists. Choose a new file.", json, 1);
        }
        Err(e) => return emit_error(&format!("Could not create the setup file. {e}"), json, 1),
    };
    if let Err(e) = output.write_all(&bytes).and_then(|_| output.sync_all()) {
        return emit_error(
            &format!("Could not save the complete package. {e}"),
            json,
            1,
        );
    }
    let skipped = package["skipped"].as_u64().unwrap_or_default();
    if json {
        return print_json(&json!({"exported":true, "file":file, "skipped":skipped}));
    }
    out_line(&format!(
        "Saved {}. Sign in again on the other computer.",
        file.display()
    ))?;
    if skipped > 0 {
        out_line(&format!(
            "Skipped {skipped} model choices that could not be exported safely."
        ))?;
    }
    Ok(ExitCode::SUCCESS)
}

pub(super) fn import(
    api: &dyn PresetApi,
    file: &Path,
    apply: bool,
    json: bool,
) -> io::Result<ExitCode> {
    let mut bytes = Vec::new();
    if let Err(e) = File::open(file).and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes)) {
        return emit_error(&format!("Could not read the setup file. {e}"), json, 1);
    }
    if bytes.len() as u64 > LIMIT {
        return emit_error("Choose a setup file up to 2 MB.", json, 1);
    }
    let Ok(package) = serde_json::from_slice::<Value>(&bytes) else {
        return emit_error("Choose an Eva setup JSON file.", json, 1);
    };
    transfer(api, package, apply, false, json)
}

pub(super) fn add(
    api: &dyn PresetApi,
    name: String,
    model: String,
    roles: Vec<String>,
    thinking: Option<String>,
    json: bool,
) -> io::Result<ExitCode> {
    // Keep the entire selector intact, including provider variants and effort.
    // The setup service validates the roles and model IDs for both clients.
    let mut models = std::collections::BTreeMap::from([("default", model.as_str())]);
    for pair in &roles {
        let Some((role, selector)) = pair.split_once('=').map(|(r, s)| (r.trim(), s.trim()))
            .filter(|(r, s)| !r.is_empty() && !s.is_empty()) else {
            return emit_error("Give each role a model, for example --role plan=vendor/large.", json, 1);
        };
        if models.insert(role, selector).is_some() {
            return emit_error("Choose each role once. The first model already sets the default.", json, 1);
        }
    }
    let package = json!({"format":"eva-setup-v1","omp_presets":[{
        "name":name, "model_roles":models, "thinking_level":thinking
    }]});
    transfer(api, package, true, true, json)
}

fn transfer(
    api: &dyn PresetApi,
    package: Value,
    apply: bool,
    adding: bool,
    json: bool,
) -> io::Result<ExitCode> {
    let mut request = json!({"package":package, "apply":false});
    let mut result = match api.post(PATH, &request) {
        Ok(result) => result,
        Err(e) => return emit_error(&e.user_message(), json, 1),
    };
    let Some(additions) = result["add"].as_array() else {
        return emit_error("Update Eva to import your setup.", json, 1);
    };
    // A preset that can be saved is saved. What it still needs is printed below it.
    if adding && additions.is_empty() {
        if let Some(reason) = result["reconnect"][0].as_str() {
            return emit_error(reason, json, 1);
        }
    }
    if apply && !additions.is_empty() {
        let Some(review) = result["review"].as_str() else {
            return emit_error("Update Eva to import your setup.", json, 1);
        };
        request["apply"] = json!(true);
        request["review"] = json!(review);
        result = match api.post(PATH, &request) {
            Ok(value) if value["applied"] == true => value,
            Ok(_) => return emit_error("Eva did not confirm the import.", json, 1),
            Err(e) => return emit_error(&e.user_message(), json, 1),
        };
    }
    if json {
        return print_json(&result);
    }
    let count = |key: &str| result[key].as_array().map_or(0, Vec::len);
    let status = match (apply, count("add")) {
        (_, 0) => "No changes".to_owned(),
        (true, n) => format!("Added {n}"),
        (false, n) => format!("To add {n}"),
    };
    out_line(&format!(
        "{status}   Unchanged {}   Review {}",
        count("keep"),
        count("reconnect")
    ))?;
    for (field, prefix) in [("add", "+"), ("reconnect", "·")] {
        for line in result[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            out_line(&format!("  {prefix} {line}"))?;
        }
    }
    if !apply && count("add") > 0 {
        out_line("Run the same command with --apply to import these choices.")?;
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeApi(RefCell<Vec<Value>>);
    impl PresetApi for FakeApi {
        fn get(&self, path: &str) -> Result<Value, DaemonError> {
            assert_eq!(path, PATH);
            Ok(json!({"format":"eva-setup-v1", "plugins":["docs"], "skipped":2}))
        }
        fn post(&self, path: &str, body: &Value) -> Result<Value, DaemonError> {
            assert_eq!(path, PATH);
            self.0.borrow_mut().push(body.clone());
            if body["package"] == json!({"format":"eva-setup-v1"}) {
                return Ok(json!({"applied":false,"add":[], "keep":[], "reconnect":[]}));
            }
            let row = "OMP provider · sign in";
            match body["package"]["omp_presets"][0]["name"].as_str() {
                Some("taken") => {
                    return Ok(json!({"review":"r","applied":false,"add":[],"keep":[],"reconnect":[row]}))
                }
                Some("signed-out") => {
                    return Ok(json!({"review":"r","applied":body["apply"],"add":["demo"],"keep":[],"reconnect":[row]}))
                }
                _ => (),
            }
            Ok(
                json!({"review":"reviewed", "applied":body["apply"], "add":["demo"], "keep":[], "reconnect":[]}),
            )
        }
    }

    #[test]
    fn setup_file_and_omp_add_preview_before_applying() {
        let api = FakeApi::default();
        let file = std::env::temp_dir().join(format!(
            "eva-preset-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert_eq!(export(&api, &file, true).unwrap(), ExitCode::SUCCESS);
        assert_ne!(export(&api, &file, true).unwrap(), ExitCode::SUCCESS);
        assert_eq!(
            import(&api, &file, false, false).unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(api.0.borrow().len(), 1);
        assert_eq!(api.0.borrow()[0]["apply"], false);
        assert_eq!(import(&api, &file, true, false).unwrap(), ExitCode::SUCCESS);
        assert_eq!(api.0.borrow()[2]["review"], "reviewed");
        assert_eq!(api.0.borrow()[2]["package"]["plugins"], json!(["docs"]));
        assert_eq!(api.0.borrow()[2]["package"]["skipped"], 2);
        let code = add(
            &api,
            "demo".into(),
            "provider/model".into(),
            vec![],
            Some("high".into()),
            true,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(
            api.0.borrow()[4]["package"]["omp_presets"][0]["model_roles"]["default"],
            "provider/model"
        );
        assert_eq!(api.0.borrow()[4]["apply"], true);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_preset_reviews_all_roles_once_and_rejects_repeated_assignments() {
        let api = FakeApi::default();
        let save = |roles: &[&str]| add(
            &api, "daily".into(), "vendor/main".into(),
            roles.iter().map(|s| s.to_string()).collect(), Some("medium".into()), true,
        ).unwrap();
        for bad in [&["plan"][..], &["task="], &["=vendor/a"], &["default=vendor/b"],
                    &["task=vendor/a", "task=vendor/b"]] {
            assert_ne!(save(bad), ExitCode::SUCCESS);
        }
        assert!(api.0.borrow().is_empty());
        assert_eq!(save(&["plan=vendor/large:high", "task=openrouter/vendor/fast:free"]), ExitCode::SUCCESS);
        let calls = api.0.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["apply"], false);
        assert_eq!(calls[1]["apply"], true);
        assert_eq!(calls[1]["review"], "reviewed");
        assert_eq!(calls[0]["package"], calls[1]["package"]);
        assert_eq!(calls[1]["package"]["omp_presets"][0], json!({
            "name":"daily", "thinking_level":"medium",
            "model_roles":{"default":"vendor/main","plan":"vendor/large:high","task":"openrouter/vendor/fast:free"}
        }));
    }

    #[test]
    fn a_preset_is_saved_when_only_its_provider_still_needs_a_sign_in() {
        for (name, code, requests) in [("signed-out", ExitCode::SUCCESS, 2), ("taken", ExitCode::from(1), 1)] {
            let api = FakeApi::default();
            assert_eq!(add(&api, name.into(), "provider/model".into(), vec![], None, false).unwrap(), code);
            assert_eq!(api.0.borrow().len(), requests, "{name}");
        }
    }

    #[test]
    fn setup_without_additions_does_not_send_an_apply_request() {
        let api = FakeApi::default();
        for json in [true, false] {
            let package = json!({"format":"eva-setup-v1"});
            assert_eq!(
                transfer(&api, package, true, false, json).unwrap(),
                ExitCode::SUCCESS
            );
        }
        assert_eq!(api.0.borrow().len(), 2);
        assert!(api.0.borrow().iter().all(|body| body["apply"] == false));
    }
}
