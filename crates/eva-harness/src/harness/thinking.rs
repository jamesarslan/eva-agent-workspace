//! Text without the thinking that some models write into their answer.

/// How a request may think.
#[derive(Clone, Copy, Default)]
pub(super) struct Thinking {
    pub(super) less: bool,
}

/// Lightweight inline thinking-tag stripper matching `eva_router::strip_thinking` for
/// `<think>`, `<thinking>`, and `<|begin_of_thought|>` blocks (plus lone closing tags),
/// preserving tags inside backtick fenced code blocks.
pub(super) fn strip_inline_thinking(input: &str) -> String {
    const PAIRS: [(&str, &str); 3] = [
        ("<think>", "</think>"),
        ("<thinking>", "</thinking>"),
        ("<|begin_of_thought|>", "<|end_of_thought|>"),
    ];
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut in_think: Option<usize> = None;
    let mut fence: Option<usize> = None;
    let mut at_line_start = true;

    while i < bytes.len() {
        if at_line_start && in_think.is_none() {
            let line_end = input[i..].find('\n').map(|n| i + n).unwrap_or(bytes.len());
            let line = input[i..line_end].trim_end_matches('\r');
            let trimmed = line.trim_start_matches(' ');
            let leading_spaces = line.len() - trimmed.len();
            if leading_spaces <= 3 && trimmed.starts_with("```") {
                let ticks = trimmed.bytes().take_while(|&b| b == b'`').count();
                if let Some(open_ticks) = fence {
                    if ticks >= open_ticks && trimmed[ticks..].trim().is_empty() {
                        fence = None;
                    }
                } else if !trimmed[ticks..].contains('`') {
                    fence = Some(ticks);
                }
            }
        }

        if fence.is_none() {
            let rest = &input[i..];
            if let Some(idx) = in_think {
                let close = PAIRS[idx].1;
                if rest.len() >= close.len()
                    && rest.as_bytes()[..close.len()].eq_ignore_ascii_case(close.as_bytes())
                {
                    i += close.len();
                    in_think = None;
                    at_line_start = false;
                    continue;
                }
            } else {
                let mut matched = false;
                for (idx, (open, close)) in PAIRS.iter().enumerate() {
                    if rest.len() >= open.len()
                        && rest.as_bytes()[..open.len()].eq_ignore_ascii_case(open.as_bytes())
                    {
                        i += open.len();
                        in_think = Some(idx);
                        at_line_start = false;
                        matched = true;
                        break;
                    }
                    if rest.len() >= close.len()
                        && rest.as_bytes()[..close.len()].eq_ignore_ascii_case(close.as_bytes())
                    {
                        out.clear();
                        i += close.len();
                        at_line_start = false;
                        matched = true;
                        break;
                    }
                }
                if matched {
                    continue;
                }
            }
        }

        let ch = input[i..].chars().next().unwrap();
        if in_think.is_none() {
            out.push(ch);
        }
        at_line_start = ch == '\n';
        i += ch.len_utf8();
    }

    out
}
