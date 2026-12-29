//! Built-in tools for files, commands, on-demand tool loading, skills, questions, and todos.

pub mod ask_user;
pub(crate) mod command;
pub(crate) mod command_exit;
mod command_help;
pub(crate) mod edit;
mod command_jobs;
mod command_output;
pub(crate) mod command_sandbox;
mod command_stop;
#[cfg(windows)]
mod command_windows;
pub(crate) mod core_texts;
mod edit_help;
mod file_lines;
pub(crate) mod fs;
mod hidden_signs;
pub(crate) mod load_tools;
pub(crate) mod paths;
pub(crate) mod read_skill;
mod search;
pub(crate) mod shell;
pub mod todo;
pub(crate) mod walk;
mod writing;

pub use ask_user::{parse_ask_user_batch, AskUserTool, ASK_USER_NAME};
pub use command::{format_command_line, is_from_a_program, run_mark, RunCommandTool, RUN_MARK};
pub use command_stop::{stop_running_commands, works_with_others};
pub use edit::{Edit, EditFileTool};
pub use fs::{is_no_change_output, ListDirTool, ReadFileTool, WriteFileTool};
pub use search::SearchFilesTool;
pub use walk::files_below;
pub use todo::{format_todo_output, TodoItem, TodoStatus, UpdateTodoTool, UPDATE_TODO_NAME};
