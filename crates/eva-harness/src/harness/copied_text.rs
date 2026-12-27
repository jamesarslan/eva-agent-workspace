//! Line numbers and notes of Eva that a model copied from a result into what it writes.

use serde_json::Value;

use super::Harness;
use crate::line_numbers::{strip_copied_line_numbers_for_write, strip_edit_args_for_shown_listings, ShownListings};
use crate::tools::fs::{HARNESS_NOTES_LEFT_OUT_NOTE, LINE_NUMBERS_LEFT_OUT_NOTE};

impl Harness {
    /// The arguments of a call that writes to a file, without what was copied from `shown`, and
    /// what to tell the model about it.
    pub(super) fn without_copied_text(&self, tool: &str, args: &Value, shown: &ShownListings) -> (Value, Option<&'static str>) {
        let mut args = args.clone();
        if shown.is_empty() {
            return (args, None);
        }
        let left_out = match tool {
            "write_file" => clean_text(&mut args, "content", shown),
            "edit_file" => self.clean_edits(&mut args, shown),
            _ => None,
        };
        (args, left_out)
    }

    fn clean_edits(&self, args: &mut Value, shown: &ShownListings) -> Option<&'static str> {
        let file = args["path"].as_str().and_then(|path| self.workspace.resolve_existing(path).ok());
        let current = file.and_then(|file| std::fs::read_to_string(file).ok());
        clean_edit(args, current.as_deref(), shown)
    }
}

/// Clean both texts when that makes the old one fit, and only the new one otherwise.
fn clean_edit(edit: &mut Value, current: Option<&str>, shown: &ShownListings) -> Option<&'static str> {
    let replace_all = edit["replace_all"].as_bool().unwrap_or(false);
    let texts = edit["old_text"].as_str().zip(edit["new_text"].as_str()).zip(current);
    let fitting = texts.and_then(|((old, new), current)| strip_edit_args_for_shown_listings(old, new, current, replace_all, shown));
    let Some((old, new, had_numbers, _)) = fitting else {
        return clean_text(edit, "new_text", shown);
    };
    edit["old_text"] = old.into();
    edit["new_text"] = new.into();
    Some(if had_numbers { LINE_NUMBERS_LEFT_OUT_NOTE } else { HARNESS_NOTES_LEFT_OUT_NOTE })
}

fn clean_text(args: &mut Value, name: &str, shown: &ShownListings) -> Option<&'static str> {
    let clean = strip_copied_line_numbers_for_write(args[name].as_str()?, shown)?;
    args[name] = clean.into();
    Some(LINE_NUMBERS_LEFT_OUT_NOTE)
}
