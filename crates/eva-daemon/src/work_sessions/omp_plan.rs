//! OMP asks before it works on a plan. Eva shows the whole plan, not only its first lines.
use super::*;

const MOST: u64 = 256 * 1024;

/// The plan's text, only from a Markdown file in OMP's record of this session or in the folder.
fn read(path: &Path, roots: &[PathBuf]) -> Option<String> {
    let path = path.canonicalize().ok()?;
    let inside = roots.iter().filter_map(|r| r.canonicalize().ok()).any(|root| path.starts_with(root));
    let meta = std::fs::metadata(&path).ok()?;
    if !inside || !meta.is_file() || meta.len() > MOST || path.extension().is_none_or(|e| e != "md") {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// Put the plan into the question. The file's place stays out of the page.
pub(super) async fn attach(live: &LiveWorkSession, client: &OmpRpcClient, payload: &mut Value) {
    let Some(file) = payload.as_object_mut().and_then(|p| p.remove("plan_file")) else { return };
    let title = payload["title"].as_str().unwrap_or_default().to_owned();
    let (question, preview) = title.split_once("\n\n").unwrap_or((&title, ""));
    let mut roots = vec![live.cwd.clone()];
    if let Some(record) = client.get_state().await.ok().and_then(|s| s["sessionFile"].as_str().map(PathBuf::from)) {
        roots.push(record.with_extension(""));
    }
    let text = file.as_str().and_then(|path| read(Path::new(path), &roots));
    payload["plan"] = json!({"text":text.as_deref().unwrap_or(preview), "whole":text.is_some()});
    payload["text"] = json!(question);
    payload["title"] = json!(question);
}

/// Write out what a page would hide in the words of a question. The choices stay as they are,
/// because the answer names one of them.
pub(super) fn write_out(payload: &mut Value) {
    for place in ["/title", "/message", "/text", "/plan/text"] {
        if let Some(Value::String(text)) = payload.pointer_mut(place) {
            *text = eva_approvals::visible(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_shows_what_a_page_would_hide() {
        let hidden = "Delete\u{200b} a\u{202e}b";
        let mut asked = json!({"title":hidden, "message":hidden, "text":hidden, "plan":{"text":hidden, "whole":true}, "options":[hidden]});
        write_out(&mut asked);
        let shown = "Delete<U+200B> a<U+202E>b";
        assert_eq!(asked, json!({"title":shown, "message":shown, "text":shown, "plan":{"text":shown, "whole":true}, "options":[hidden]}));
    }

    #[test]
    fn a_plan_is_read_only_from_the_session_or_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (inside, outside) = (dir.path().join("session"), dir.path().join("other"));
        for d in [&inside, &outside] {
            std::fs::create_dir(d).unwrap();
            std::fs::write(d.join("plan.md"), "# Plan").unwrap();
        }
        std::fs::write(inside.join("plan.txt"), "text").unwrap();
        let roots = [inside.clone()];
        assert_eq!(read(&inside.join("plan.md"), &roots).as_deref(), Some("# Plan"));
        assert_eq!(read(&inside.join("../other/plan.md"), &roots), None);
        assert_eq!(read(&inside.join("plan.txt"), &roots), None);
        assert_eq!(read(&inside.join("missing.md"), &roots), None);
    }
}
