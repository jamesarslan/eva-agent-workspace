//! Eva's own agent harness: the loop that lets a model work on a task with tools.
#![forbid(unsafe_code)]

pub mod approval;
pub mod cancel;
pub(crate) mod command_time;
pub(crate) mod command_words;
pub mod context;
pub mod error;
pub mod event;
pub(crate) mod excerpt;
pub mod harness;
mod in_place;
pub mod instructions;
pub mod kept;
pub mod line;
pub(crate) mod line_numbers;
pub mod message;
pub mod model;
pub mod phrases;
mod picture_room;
pub mod questions;
pub(crate) mod repair;
pub(crate) mod saved_outputs;
pub mod schema;
pub mod session;
mod step_detail;
mod step_words;
pub mod skills;
mod stamp;
pub mod text;
pub mod tool;
pub mod tools;
pub mod tuning;
pub(crate) mod work_context;
pub mod workspace;

pub use cancel::{Cancel, CancelRef};
pub use approval::{
    ApprovalDecision, ApprovalGate, ApprovalOutcome, ApprovalPolicy, ApprovalRequest, ToolKind,
    SAID_NO_AND,
};
pub use command_time::asked_time;
pub use command_words::shown_command;
pub use context::{
    build_model_view, is_context_too_long, ContextBudget, SentBack, TokenEstimator,
    DEFAULT_COMPACT_AT_RATIO, DEFAULT_RESERVE_FOR_REPLY, DEFAULT_WINDOW_TOKENS, EMPTY_LENGTH_STOP,
};
pub use error::{without_page, HarnessError};
pub use in_place::{hold_settings, replace_settings, write as write_in_place};
pub use kept::{checksum, Back, BeforeTurn, Change, ChangedFile, Kept, KeptRow, LastChange, Tests};
pub use line::stream_agent;
pub use event::{CompactionAction, HarnessEvent, StopReason};
pub use excerpt::start_and_end;
pub use harness::{
    can_check, reading_checks, Answered, EmptyAnswerReason, Harness, HarnessConfig, LastAsk, LastCheck, Shortened, SmallWindow, StepObserver,
    ToolSecretHook, TurnResult, UsageObserver, WaitObserver, WaitingTools,
    DEFAULT_COMMAND_TIMEOUT, DEFAULT_COMMAND_TIMEOUT_MAX, DEFAULT_MAX_DECLINES,
};
pub use instructions::{
    render_instructions, render_instructions_for, PromptSize, COMPACT_WINDOW_MAX,
    READ_ONLY_INSTRUCTIONS, STANDARD_WINDOW_MAX,
};
pub use message::{
    is_kept, kept_by, kept_for, FinishReason, ImageRef, Message, ModelReply, ToolCall, Usage,
    FROM_EVA, PDF, TURN_STOPPED_BY_PERSON,
};
pub use model::{
    crowd, damaged_picture, first_word_wait, is_llama, is_nearby, is_opencode, names_field, note_about_picture, picture_not_taken, places, prompt_exceeds_window, readers,
    reading_time, refused_images, reported_cost, sent, set_places, stated_context_limit, stream_error, transport_error, was_unreadable, Crowd, Model, ModelProgress,
    OpenAiClient, OpenAiConfig, Refusals, ServerNews, Silence, Stage, OPENCODE_SESSION_HEADER,
};
pub use eva_router::{keep_from_commands, own_key, own_key_values, without_own_keys};
pub use step_detail::StepDetail;
pub use step_words::{step_words, StepWords};
pub use phrases::{skill_label, step_kind, tool_action_phrase, tool_finish_phrase, tool_start_phrase};
pub use picture_room::{NoRoom, PictureRoom, Wants};
pub use questions::{
    block_on_future, next_question_batch_id, normalize_html_form_questions,
    normalize_question_tool_args, normalize_structured_questions, AutoDeclineQuestionGate,
    FnQuestionGate, QuestionAnswer, QuestionBatch, QuestionBatchResponse, QuestionFuture,
    QuestionGate, QuestionItem, QuestionOption,
};
pub use saved_outputs::{
    delete_session_file, delete_session_file_report, dir_has_symlink, dir_size_no_links,
    remove_dir_no_links, remove_file_no_links, session_size,
};
pub use tools::{files_below, run_mark, RUN_MARK};
pub use session::{
    beside, delete_beside, find_latest_session, glance, hold, holder, keep_beside, list_sessions, name_session, named_copy, session_name, Glance, Held, InUse, Parts, Session, SessionInfo, SessionRecord, SessionSummary,
};
pub use text::Text;
pub use skills::{project_skill_dirs, SkillMeta, SkillRegistry, MAX_SKILL_BYTES};
pub use tool::{default_tools, Tool, ToolContext, ToolOutput, ToolSpec};
pub use tools::{
    format_todo_output, is_from_a_program, is_no_change_output, parse_ask_user_batch, AskUserTool, Edit,
    TodoItem, TodoStatus, UpdateTodoTool, ASK_USER_NAME, UPDATE_TODO_NAME,
};
pub use tuning::HarnessTuning;
pub use workspace::{Opened, Workspace, ATTACHED};
