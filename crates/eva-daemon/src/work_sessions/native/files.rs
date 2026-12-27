//! `save_attached`: copies a file that the person sent to this session into the project. To the
//! access of the session it is a change of that file like any other.
use super::*;
use crate::db::EvaDb;
use crate::sent_files::SentFile;
use crate::work_files;
use eva_harness::{Tool, ToolContext, ToolOutput, ATTACHED};

const NAME: &str = "save_attached";

struct SaveAttached {
    db: EvaDb,
    session: String,
}

pub(super) fn tool(live: &LiveWorkSession) -> Option<Box<dyn Tool>> {
    let any = !live.db.work_files(&live.id).is_empty();
    any.then(|| Box::new(SaveAttached { db: live.db.clone(), session: live.id.clone() }) as Box<dyn Tool>)
}

fn words<'a>(args: &'a Value, name: &str) -> &'a str {
    args.get(name).and_then(Value::as_str).unwrap_or_default()
}

/// The request as the ordinary write that it is, so that the same rules decide about it. Its content
/// is a sentence for the person.
pub(super) fn as_write(req: &ApprovalRequest) -> Option<ApprovalRequest> {
    let over = if req.arguments["overwrite"] == true { " It replaces a file that is already there." } else { "" };
    let content = format!("A copy of {}, as you sent it.{over}", words(&req.arguments, "file"));
    (req.tool_name == NAME).then(|| ApprovalRequest {
        tool_name: "write_file".into(),
        kind: ToolKind::FileWrite,
        summary: req.summary.clone(),
        arguments: json!({ "path": words(&req.arguments, "to"), "content": content }),
    })
}

/// Eva writes the summary of every request herself, so a model cannot make another write look like one.
pub(super) fn is_copy(req: &ApprovalRequest) -> bool {
    req.tool_name == "write_file" && req.summary.starts_with("Copy ")
}

impl SaveAttached {
    fn find(&self, raw: &str) -> Result<SentFile, String> {
        let files = self.db.work_files(&self.session);
        let name = raw.trim().strip_prefix(ATTACHED).unwrap_or(raw.trim());
        files.iter().find(|f| f.name == name).cloned().ok_or_else(|| {
            let names: Vec<String> = files.iter().map(|f| format!("{ATTACHED}{}", f.name)).collect();
            format!("There is no attached file with this name. The attached files are: {}.", names.join(", "))
        })
    }
}

impl Tool for SaveAttached {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        "Copy a file the person attached to this session into the project, byte for byte, so that commands and other tools can use it. A file that is already there stays, unless overwrite is true."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "file": { "type": "string", "description": "The attached file, such as attached/report.xlsx." },
                "to": { "type": "string", "description": "Path of the copy relative to the workspace root, with its file name." },
                "overwrite": { "type": "boolean", "description": "Optional; true replaces a file that is already there (default false)." }
            },
            "required": ["file", "to"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::FileWrite
    }

    fn summarize(&self, args: &Value) -> String {
        let over = if args["overwrite"] == true { ", replacing a file that is there" } else { "" };
        format!("Copy {} to {}{over}", words(args, "file"), words(args, "to"))
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let file = match self.find(words(&args, "file")) {
            Ok(file) => file,
            Err(why) => return ToolOutput::err(why),
        };
        let to = match ctx.workspace.resolve_for_write(words(&args, "to")) {
            Ok(to) => to,
            Err(e) => return ToolOutput::err(e.to_string()),
        };
        let shown = ctx.workspace.display_path(&to);
        if to.is_dir() {
            return ToolOutput::err(format!("{shown} is a folder. Name the file as well, such as {shown}/{}.", file.name));
        }
        let replaces = to.symlink_metadata().is_ok();
        if replaces && args["overwrite"] != true {
            return ToolOutput::err(format!("{shown} is already there, so nothing was copied. Choose another name, or set overwrite to true when the person wants it replaced."));
        }
        let from = work_files::folder(&self.db.data_dir(), &self.session).join(&file.id);
        let copied = (|| {
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            // Only the bytes: the copy gets the rights of an ordinary file of the project.
            std::io::copy(&mut std::fs::File::open(&from)?, &mut std::fs::File::create(&to)?)
        })();
        match copied {
            Ok(size) => {
                let done = if replaces { "Replaced" } else { "Wrote" };
                let hidden = if file.guarded && file.kind == "text" {
                    " Something in it looked like a key, so the copy has a placeholder there. Tell the person."
                } else {
                    ""
                };
                ToolOutput::ok(format!("{done} {shown} ({size} bytes) from {ATTACHED}{}.{hidden}", file.name), format!("Copied {ATTACHED}{} to {shown}", file.name))
            }
            Err(e) => ToolOutput::err(format!("Could not copy the file to {shown}: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sent_files::{keep_bytes, Place};

    struct Desk {
        db: EvaDb,
        workspace: Workspace,
    }
    impl Desk {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("eva-attached-{}", Uuid::new_v4().simple()));
            std::fs::create_dir_all(dir.join("project/data")).unwrap();
            Self { db: EvaDb::open(dir.join("data/eva.db")).unwrap(), workspace: Workspace::new(dir.join("project")).unwrap() }
        }
        fn attach(&self, session: &str, name: &str, bytes: &[u8]) -> SentFile {
            let dir = work_files::folder(&self.db.data_dir(), session);
            let arrived = keep_bytes(&self.db, &dir, name, Place::Work, bytes).unwrap();
            let file = arrived.keep(|file| self.db.add_work_file(session, file)).unwrap();
            self.db.mark_work_files(session, std::slice::from_ref(&file), true).unwrap();
            file
        }
        fn save(&self, session: &str, args: Value) -> ToolOutput {
            let stop = AtomicBool::new(false);
            SaveAttached { db: self.db.clone(), session: session.into() }.run(args, &ToolContext::new(&self.workspace, &stop))
        }
        fn read(&self, path: &str) -> Vec<u8> {
            std::fs::read(self.workspace.root().join(path)).unwrap()
        }
    }
    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.workspace.root().parent().unwrap());
        }
    }

    #[test]
    fn an_attached_file_is_copied_into_the_project_and_nowhere_else() {
        let desk = Desk::new();
        desk.attach("one", "../../sales.csv", b"day,sum\n");
        desk.attach("two", "other.csv", b"private");
        let save = |file: &str, to: &str| desk.save("one", json!({ "file": file, "to": to }));
        let done = save("attached/sales.csv", "data/new/sales.csv");
        assert!(!done.is_error && done.content.starts_with("Wrote data/new/sales.csv (8 bytes)"), "{}", done.content);
        assert_eq!(desk.read("data/new/sales.csv"), b"day,sum\n");
        for (file, to) in [
            ("attached/other.csv", "x"), ("attached/../two/other.csv", "x"), ("/etc/hosts", "x"),
            ("attached/sales.csv", "../x"), ("attached/sales.csv", "/tmp/x"), ("attached/sales.csv", ""), ("attached/sales.csv", "data"),
        ] {
            assert!(save(file, to).is_error, "{file} to {to}");
        }
    }

    #[test]
    fn a_file_that_is_there_is_replaced_only_when_the_call_says_so() {
        let desk = Desk::new();
        let secret = ["ghp_", "0123456789abcdefghijABCDEFGHIJ012345"].concat();
        desk.attach("one", "notes.md", format!("new {secret}").as_bytes());
        std::fs::write(desk.workspace.root().join("notes.md"), "old").unwrap();
        let call = json!({ "file": "attached/notes.md", "to": "notes.md" });
        let refused = desk.save("one", call.clone());
        assert!(refused.is_error && refused.content.contains("already there") && desk.read("notes.md") == b"old");
        let mut call = call;
        call["overwrite"] = json!(true);
        assert_eq!(SaveAttached { db: desk.db.clone(), session: "one".into() }.summarize(&call), "Copy attached/notes.md to notes.md, replacing a file that is there");
        let done = desk.save("one", call);
        assert!(done.content.starts_with("Replaced notes.md") && done.content.contains("placeholder"), "{}", done.content);
        assert!(!String::from_utf8(desk.read("notes.md")).unwrap().contains(&secret));
    }

    #[test]
    fn the_access_of_the_session_decides_as_for_any_other_write() {
        let folder = std::env::temp_dir();
        let decided = |to: &str, mode| {
            let request = ApprovalRequest {
                tool_name: NAME.into(), kind: ToolKind::FileWrite, summary: "Copy a to b".into(),
                arguments: json!({ "file": "attached/a.csv", "to": to }),
            };
            let write = as_write(&request).unwrap();
            assert_eq!(write.arguments["path"], to);
            assert_eq!(whole_change(&write), "A copy of attached/a.csv, as you sent it.");
            decide(mode, &eva_approvals::judge_call(&write.tool_name, &write.arguments, &folder))
        };
        assert_eq!(decided("data/a.csv", Mode::Everything(Default::default())), Verdict::Run);
        assert_eq!(decided("data/a.csv", Mode::Smart), Verdict::Run);
        for mode in [Mode::Changes, Mode::Strict] {
            assert_eq!(decided("data/a.csv", mode), Verdict::Ask(eva_approvals::ASKS_EACH));
        }
        for private in ["../a.csv", ".env", ""] {
            assert_ne!(decided(private, Mode::Smart), Verdict::Run, "{private}");
        }
    }
}
