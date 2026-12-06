//! Unified serialisable event enum combining lane events and harness events.

use eva_harness::HarnessEvent;
use serde::{Deserialize, Serialize};

/// Lane lifecycle and failover events emitted around harness execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LaneEvent {
    /// A configured lane is starting to handle the turn.
    LaneStarted {
        lane_id: String,
        label: String,
        model: String,
        read_only: bool,
    },
    /// A lane failed to answer the turn.
    LaneFailed {
        lane_id: String,
        label: String,
        message: String,
    },
    /// Moving from a lane that failed before output to the next available lane.
    LaneChanged {
        from_lane_id: String,
        from_label: String,
        to_lane_id: String,
        to_label: String,
        message: String,
    },
}

/// Live events emitted during a multi-lane harness turn.
///
/// Serialises as a single flat JSON object tagged by `"type"` so the daemon can
/// forward events directly to the web interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TurnEvent {
    Lane(LaneEvent),
    Harness(HarnessEvent),
}

impl From<LaneEvent> for TurnEvent {
    fn from(event: LaneEvent) -> Self {
        TurnEvent::Lane(event)
    }
}

impl From<HarnessEvent> for TurnEvent {
    fn from(event: HarnessEvent) -> Self {
        TurnEvent::Harness(event)
    }
}
