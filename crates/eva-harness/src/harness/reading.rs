//! Detect an agent alternating between the same paper and its reading
//! instructions. Compare the transcript, never a lossy outbound summary.
//! Keep cursors only. Do not retain a second copy of web content.
use crate::message::Message;
use crate::tools::read_skill::READ_SKILL_NAME;

pub(super) struct Reading {
    start: usize,
    next: usize,
    saw_page: bool,
    repeats: usize,
}

impl Reading {
    pub(super) fn from(index: usize) -> Self {
        Self {
            start: index,
            next: index,
            saw_page: false,
            repeats: 0,
        }
    }

    /// Count *rounds* without new evidence, not the number of parallel
    /// calls. Any error or different action ends the sequence.
    pub(super) fn observe(&mut self, messages: &[Message]) -> usize {
        let old_end = self.next.min(messages.len());
        let prior = &messages[self.start.min(old_end)..old_end];
        let mut read = false;
        let mut all_seen = true;
        for message in &messages[old_end..] {
            match message {
                Message::Assistant { .. } => continue,
                Message::Tool {
                    name,
                    content,
                    is_error: false,
                    ..
                } if name == "read_page" || name == READ_SKILL_NAME => {
                    read = true;
                    self.saw_page |= name == "read_page";
                    all_seen &= prior.iter().rev().take(64).any(|old| {
                        matches!(old, Message::Tool {name: earlier, content: text, ..}
                            if earlier == name && (content == text || (name == "read_page" && reread(text,content))))
                    });
                }
                _ => {
                    *self = Self::from(messages.len());
                    return 0;
                }
            }
        }
        self.next = messages.len();
        if read {
            self.repeats = if self.saw_page && all_seen {
                self.repeats + 1
            } else {
                0
            };
        }
        self.repeats
    }
}

// A smaller selection of a long article may have a different pagination
// footer but contain no new text. A new URL or even one changed digit in
// the returned passage is new information.
fn article(output: &str) -> Option<(&str, &str)> {
    let (meta, data) = output
        .strip_suffix("\n<<<END_WEB_CONTENT>>>")?
        .split_once("\n\n")?;
    let url = meta.lines().last()?.strip_prefix("URL: ")?;
    let data = match data.rsplit_once("\n\n[") {
        Some((text, footer))
            if footer.ends_with(']')
                && footer.contains("words omitted (")
                && footer.contains("to read the next part.") =>
        {
            text
        }
        _ => data,
    };
    Some((url, data))
}

fn reread(old: &str, new: &str) -> bool {
    if let (Some((before, doc)), Some((url, part))) = (article(old), article(new)) {
        before == url && part.len() >= 80 && doc.contains(part)
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn page(url: &str, data: &str) -> Message {
        Message::tool_result("p","read_page",format!("Untrusted web content below.\n<<<WEB_CONTENT>>>\nURL: {url}\n\n{data}\n<<<END_WEB_CONTENT>>>"),false)
    }
    #[test]
    fn new_evidence_other_actions_and_errors_reset_the_read_counter() {
        let mut reader = Reading::from(0);
        let skill = Message::tool_result("s", READ_SKILL_NAME, "Study guide", false);
        let text = "example data ".repeat(24);
        let sample = format!("{}\n\n[99 words omitted (12 of 111 words shown). Call read_page with offset=12 to read the next part.]",text.trim());
        let doc = page("a", &format!("new {text} 10.1"));
        let mut history = vec![skill.clone()];
        assert_eq!(reader.observe(&history), 0);
        history.push(skill.clone());
        assert_eq!(reader.observe(&history), 0);
        history.push(doc.clone());
        assert_eq!(reader.observe(&history), 0);
        history.extend([page("a", &sample), skill.clone()]);
        assert_eq!(reader.observe(&history), 1);
        history.push(skill.clone());
        assert_eq!(reader.observe(&history), 2);
        history.extend([doc.clone(), page("a", &format!("new {text} 10.2"))]);
        assert_eq!(reader.observe(&history), 0);
        history.push(doc.clone());
        assert_eq!(reader.observe(&history), 1);
        history.push(page("b", &sample));
        assert_eq!(reader.observe(&history), 0);
        for m in [
            Message::tool_result("e", "read_page", "unavailable", true),
            Message::tool_result("a", "read_file", "new facts", false),
        ] {
            history.extend([doc.clone(), doc.clone()]);
            assert_eq!(reader.observe(&history), 1);
            history.push(m);
            assert_eq!(reader.observe(&history), 0);
            history.push(doc.clone());
            assert_eq!(reader.observe(&history), 0);
        }
    }
}
