//! Events emitted by the harness so a CLI or daemon can show progress.

use serde::{Deserialize, Serialize};

use crate::questions::{QuestionBatch, QuestionBatchResponse};
use crate::tools::todo::TodoItem;

/// Why a harness turn finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// The model produced a final answer with no tool calls.
    Completed,
    /// The model hit its output length limit without issuing tool calls.
    LengthLimit,
    /// The configured maximum number of model steps was reached.
    MaxSteps,
    /// The caller cancelled the turn via the cancel flag.
    Cancelled,
}

/// What was done to free space in the model context view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionAction {
    /// Old tool results were shortened to their first and last lines.
    ShortenedToolResults,
    /// Oldest turns were replaced with a model-written summary.
    SummarizedTurns,
    /// Both old tool results were shortened and oldest turns were summarized.
    ShortenedAndSummarized,
}

/// Live events emitted during a harness turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessEvent {
    /// A piece of answer text arrived from the model.
    TextDelta { text: String },
    /// A piece of thinking text arrived from the model, kept separate from answer text.
    ThinkingDelta { text: String },
    /// A model call failed for a passing reason and will be tried again.
    ModelRetrying {
        attempt: usize,
        max_attempts: usize,
        delay_ms: u64,
        message: String,
    },
    /// A tool call is about to run.
    ToolStarted {
        tool_call_id: String,
        name: String,
        summary: String,
    },
    /// A tool call finished (succeeded, failed, or was refused).
    ToolFinished {
        tool_call_id: String,
        name: String,
        ok: bool,
        summary: String,
    },
    /// Room was made in the model context view.
    ContextCompacted {
        action: CompactionAction,
        tokens_before: usize,
        tokens_after: usize,
    },
    /// The assumed context window for this session was lowered after a limit error.
    ContextWindowLowered {
        previous_window: usize,
        new_window: usize,
        reason: String,
    },
    /// A non-fatal warning (for example, a broken skill file that was skipped).
    Warning { message: String },
    /// The agent paused to ask the user a structured batch of questions.
    QuestionsPending { batch: QuestionBatch },
    /// The user answered or dismissed a pending batch of questions.
    QuestionsAnswered { response: QuestionBatchResponse },
    /// The agent updated its live task checklist for the current turn.
    TodoUpdated { items: Vec<TodoItem> },
    /// The turn ended.
    TurnFinished { reason: StopReason, steps: usize },
}
