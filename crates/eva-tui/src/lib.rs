//! Terminal building blocks for Eva's command-line tools: a line editor, prompts that text typed
//! too early can never answer, pickers, and an answer that is laid out while it streams in.
//!
//! Everything that touches the terminal goes through [`Keys`] and a plain writer, so tests can
//! type and read the screen without one.

#![forbid(unsafe_code)]

mod art;
mod bar;
pub mod card;
#[cfg(unix)]
mod codes;
mod editor;
mod gate;
mod history;
pub mod keymap;
mod keys;
mod line;
#[cfg(unix)]
mod listen;
mod live;
mod markdown;
mod marks;
mod message;
mod motion;
mod page;
mod paint;
pub mod panels;
mod picker;
mod picture;
#[cfg_attr(not(unix), allow(dead_code))]
mod probe;
mod raw;
mod screen;
mod signs;
mod status;
mod table;
mod tell;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod text;
mod theme;
mod zone;

pub use art::{picture, start_rows, Picture, MINI, STEP as ART_STEP, STEPS as ART_STEPS};
pub use bar::bar;
pub use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
pub use editor::{did_you_mean, folded_parts, outputs, paste_size, pasted_parts, ran_piece, parse_command, Command, Editor, Folds, Input, Outcome, Typed};
pub use gate::{ask, Answer, Gate};
pub use history::{History, Past};
pub use keys::{with_alt_gr, is_interrupt, is_sleep, is_steps, Keys, TerminalKeys};
pub use line::{Line, Span};
#[cfg(unix)]
pub use listen::{answered, ask_and_go_on, ask_terminal};
pub use live::{Frame, Live};
pub use marks::{styled_line, Effect, Mark, Marker};
pub use markdown::{highlight_code, markdown_lines, InlineImage, InlineImageKind, Markdown};
pub use message::{dropped_paths, labels, named_paths, Attached, Clipboard, Helper, Mention, Mentions, Message, OnlyText, Taken};
pub use motion::{decide, motion, set_motion, why_still, Motion, Wish};
pub use page::Page;
pub use paint::{colour_on, depth, fancy_terminal, is_clickable_url, supports_links, Depth, Paint};
pub use picker::{Item, Picker};
pub use picture::{ImageProtocol, Picture as InlinePicture};
pub use probe::{dark_by_environment, Known};
#[cfg(not(unix))]
pub use probe::{answered, ask_and_go_on, ask_terminal};
pub use raw::{before_end, ends_itself, has_clear_keys, restore, sleep, AltScreen, BeforeEnd, RawMode};
pub use screen::{Action, Choice, Decide, Press, Screen, View, Way};
pub use signs::{Signs, ASKS, DONE, DOT, END, FAILED, FULL, MARK, OPEN, SCROLL_THUMB, SCROLL_TRACK, STOPPED};
pub use status::{count, fit, lasted, per_second, Fullness, Part, Status};
pub use table::{Row, Table, Took};
pub use tell::{State, Tell};
pub use text::{ago, clean, clip, clip_start, exact, pad, visible, width, wrap, Cleaner};
pub use theme::{Colour, Role, Theme, COLOUR_NAMES, THEMES};
pub use zone::{Around, Doing, PlanAs, Work, Zone, QUIET};
