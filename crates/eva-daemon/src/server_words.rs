//! What a person reads while a model server on this computer or in their network has not said a
//! word. Chat and Work say the same.

use eva_harness::{is_nearby, ServerNews};
use eva_router::{Lane, LaneKind};

pub(crate) const BUSY: &str = "Waiting for the model server. It is busy with another request.";
pub(crate) const QUEUED: &str = "Waiting for a free place at the model server. Other agents of Eva use all of them.";
pub(crate) const SILENT: &str = "Waiting for the model server. It has not answered yet.";
pub(crate) const READING: &str = "Reading";

/// Whether the server of this lane says itself what it does before its first word. That is more
/// than the plain time that a turn waits.
pub(crate) fn come_from(lane: Option<&Lane>) -> bool {
    matches!(lane.map(|lane| &lane.kind), Some(LaneKind::OpenAi { base_url, .. }) if is_nearby(base_url))
}

/// `None` when the model answers, so that nothing of this stays.
pub(crate) fn words(news: ServerNews) -> Option<&'static str> {
    match news {
        ServerNews::Busy => Some(BUSY),
        ServerNews::Queued => Some(QUEUED),
        ServerNews::Silent => Some(SILENT),
        ServerNews::Reading => Some(READING),
        ServerNews::Answers => None,
    }
}
