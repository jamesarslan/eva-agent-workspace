//! Optional metadata for a single owner-initiated Native chat turn. Tools
//! cannot supply an address, a path, a command or a pane identifier.
use super::{agent_spaces, exchange, Action, EvaDb, Request, Result, SSH};
use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};

const OFF: &str = "Remote session checks are unavailable. Review this agent’s workspace in Eva.";
const STOP: &str = "Session check stopped.";

pub(crate) struct Inventory {
    db: EvaDb,
    agent: String,
    used: AtomicBool,
}

impl Inventory {
    pub(crate) fn new(db: &EvaDb, agent: &str) -> Self {
        Self {
            db: db.clone(),
            agent: agent.to_owned(),
            used: AtomicBool::new(false),
        }
    }
    fn request(&self) -> Result<Request> {
        let db = &self.db;
        let active = db
            .agent
            .as_ref()
            .filter(|p| {
                db.direct_chat
                    && !p.archived
                    && p.options.remote_inventory
                    && Some(p.revision) == db.reviewed_agent_revision
            })
            .ok_or(OFF)?;
        let saved = agent_spaces::load(db, &self.agent)
            .map_err(|_| OFF)?
            .filter(|p| {
                !p.archived
                    && p.revision == active.revision
                    && p.options.remote_inventory
                    && p.options.remote_computer == active.options.remote_computer
                    && p.options.remote_folder == active.options.remote_folder
            })
            .ok_or(OFF)?;
        if saved.options.remote_computer.is_empty()
            || !super::valid_folder(&saved.options.remote_folder)
        {
            return Err(OFF);
        }
        Ok(Request {
            target: saved.options.remote_computer,
            folder: saved.options.remote_folder,
            action: Action::List,
        })
    }
    fn lookup(&self, cancel: &AtomicBool) -> Result<Value> {
        if cancel.load(Ordering::Acquire) {
            return Err(STOP);
        }
        let request = self.request()?;
        if self.used.swap(true, Ordering::AcqRel) {
            return Err("Use the earlier snapshot. Check again in another turn.");
        }
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| SSH)?
            .block_on(async {
                let query = exchange(&self.db, request);
                tokio::pin!(query);
                loop {
                    tokio::select! {
                        reply=&mut query=>return reply,
                        _=tokio::time::sleep(std::time::Duration::from_millis(80))=>{
                            if cancel.load(Ordering::Acquire){return Err(STOP);}
                        }
                    }
                }
            });
        if cancel.load(Ordering::Acquire) {
            return Err(STOP);
        }
        self.request()?;
        metadata(&result?)
    }
}

// Treat the other machine as untrusted. Do not copy its paths, text,
// process arguments, PIDs, pane identity keys or error strings into Chat.
fn metadata(data: &Value) -> Result<Value> {
    let items = data["sessions"]
        .as_array()
        .filter(|rows| rows.len() <= 128)
        .ok_or(SSH)?;
    let mut sessions = Vec::new();
    for row in items {
        let kind =
            super::super::machine::harness(row["harness"].as_str().ok_or(SSH)?).ok_or(SSH)?;
        let pane = match row.get("pane") {
            Some(Value::String(s)) => Some(
                s.strip_prefix('%')
                    .and_then(|n| n.parse::<u32>().ok())
                    .ok_or(SSH)?,
            ),
            None | Some(Value::Null) => None,
            _ => return Err(SSH),
        };
        sessions.push(json!({"agent":kind,"tmux_pane_number":pane}));
    }
    Ok(
        json!({"sessions":sessions,"possibly_incomplete":data["partial"].as_bool().unwrap_or(true)||items.len()==128,
        "tmux_installed":data["tmux"].as_bool().unwrap_or(false),
        "omp_found":data["omp"].as_bool().unwrap_or(false)}),
    )
}

impl Tool for Inventory {
    fn name(&self) -> &str {
        "remote_sessions"
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{},"additionalProperties":false})
    }
    fn description(&self) -> &str {
        "Only when asked to check remote agents or tmux, list agent types and pane numbers in this agent’s saved SSH folder. Once per turn. Cannot see work, prompts, output, or progress. For a terminal preview the owner can open Remote sessions in Overview."
    }
    fn summarize(&self, _: &Value) -> String {
        "Check sessions in the saved SSH folder".into()
    }
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        if !args.as_object().is_some_and(|obj| obj.is_empty()) {
            return ToolOutput::err("Use the saved folder only, without arguments.");
        }
        let result = self.lookup(ctx.cancel);
        self.db.append_audit(
            "local-owner",
            "remote_session_list",
            if result.is_ok() {
                "listed"
            } else {
                "unavailable"
            },
        );
        match result {
            Ok(data) => ToolOutput::ok(data.to_string(), self.summarize(&args)),
            Err(reason) => ToolOutput::err(reason),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_fixed_types_and_pane_numbers_leave_the_session_list() {
        let mut data = json!({"folder":"Private","user":"Private","key":"Private","error":"Private",
            "partial":false,"tmux":true,"omp":true,"sessions":[
                {"harness":"omp","pid":28351,"text":"Private","pane":"%3","cwd":"Private"},
                {"harness":"openclaw","pane":null},{"harness":"hermes","pane":"%9"}]});
        let view = metadata(&data).unwrap();
        assert_eq!(
            view["sessions"][0],
            json!({"agent":"omp","tmux_pane_number":3})
        );
        assert_eq!(
            view["sessions"][1],
            json!({"agent":"openclaw","tmux_pane_number":null})
        );
        assert_eq!(
            view["sessions"][2],
            json!({"agent":"hermes","tmux_pane_number":9})
        );
        assert!(!view.to_string().contains("Private"));
        assert!(!view.to_string().contains("28351"));
        data["sessions"][0]["pane"] = json!("%9 more");
        assert!(metadata(&data).is_err());
        data["sessions"][0]["pane"] = Value::Null;
        data["sessions"][0]["harness"] = json!("untrusted");
        assert!(metadata(&data).is_err());
        assert!(metadata(&json!({"error":"private"})).is_err());
    }
    #[test]
    fn the_reviewed_folder_must_still_be_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let c = db.open_conn().unwrap();
        c.execute_batch(r#"INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options)
           VALUES('eva',1,'sample',0,0,'{"remote_inventory":true,"remote_computer":"example","remote_folder":"workspace"}');"#).unwrap();
        db.agent = agent_spaces::load(&db, "eva").unwrap();
        let request = |db: &EvaDb| Inventory::new(db, "eva").request();
        assert!(request(&db).is_err());
        db.direct_chat = true;
        assert!(request(&db).is_err());
        db.reviewed_agent_revision = Some(1);
        let r = request(&db).unwrap();
        assert!(matches!(r.action, Action::List));
        assert_eq!(r.folder, "workspace");
        assert_eq!(r.target, "example");
        c.execute("UPDATE agent_settings SET options=replace(options,'workspace','other') WHERE dot_id='eva'",[]).unwrap();
        assert!(request(&db).is_err());
        c.execute(
            "UPDATE agent_settings SET options='{}' WHERE dot_id='eva'",
            [],
        )
        .unwrap();
        assert!(request(&db).is_err());
    }
}
