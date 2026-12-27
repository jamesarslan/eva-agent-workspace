//! `watch_video` in a Work session with Eva Native. It reads a video of the project like any other
//! file. Its two questions, a video outside the project and another model that would watch, are the
//! person's to answer whatever the access of the session is.
use super::*;
use crate::video::{Asking, Choice, NowLane, Question, Reply, Room, VideoTool, NAME};
use crate::agent_usage::OthersUsage;
use eva_harness::Tool;

pub(super) fn tool(
    live: &Arc<LiveWorkSession>, cfg: &EvaConfig, now: &NowLane, usage: OthersUsage, own_only: bool, limit: Duration, cancel: &Arc<AtomicBool>,
) -> Option<Box<dyn Tool>> {
    if Choice::load(&live.db.data_dir()).off {
        return None;
    }
    let (session, stop) = (Arc::clone(live), Arc::clone(cancel));
    let asking: Asking = Arc::new(move |question: &Question| {
        let request = ApprovalRequest {
            tool_name: NAME.into(),
            kind: ToolKind::ReadOnly,
            summary: question.title.clone(),
            arguments: json!({ "why": question.why, "about": question.body }),
        };
        match approve(&session, &request, limit, &stop) {
            ApprovalDecision::Allow => Reply::Yes { keep: session.inner.lock().is_ok_and(|inner| inner.decided_here) },
            ApprovalDecision::Deny(Some(why)) if why == DECLINED => Reply::No,
            ApprovalDecision::Deny(_) => Reply::Nobody,
        }
    });
    let mut room = Room::new(cfg, &live.db, Arc::clone(now), usage, Some(asking));
    room.own_only = own_only;
    room.session = Some(live.id.clone());
    Some(Box::new(VideoTool(room)))
}

/// The reason on the card of such a question.
pub(super) fn reason(req: &ApprovalRequest) -> Option<String> {
    (req.tool_name == NAME).then(|| req.arguments["why"].as_str().unwrap_or("Only you can decide this.").to_string())
}
