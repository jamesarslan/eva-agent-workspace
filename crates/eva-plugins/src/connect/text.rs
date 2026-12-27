//! Small readers for the ways people write a server down: a command line, JSON with comments,
//! and the plain part of YAML that other agents keep their servers in.

use serde_json::{Map, Value};

/// Split one command line into words the way a shell reads quotes. Eva starts one program and
/// never a shell, so a line that needs a shell is refused.
pub(crate) fn words(line: &str) -> Result<Vec<String>, String> {
    const ONE_PROGRAM: &str = "Eva starts one program and not a shell line. Paste only the command that starts the server.";
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') if matches!(chars.peek(), Some('"' | '\\' | '$')) => {
                word.get_or_insert_default().extend(chars.next());
            }
            (Some(_), c) => word.get_or_insert_default().push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            // A line break after a backslash continues the command. Other backslashes stay,
            // because they are how Windows writes a folder.
            (None, '\\' | '^' | '`') if matches!(chars.peek(), Some('\n' | '\r')) => {
                while chars.next_if(|c| c.is_whitespace()).is_some() {}
                out.extend(word.take());
            }
            (None, '\\') if matches!(chars.peek(), Some(' ' | '"' | '\'')) => {
                word.get_or_insert_default().extend(chars.next());
            }
            (None, '|' | ';' | '`') => return Err(ONE_PROGRAM.into()),
            (None, '&' | '>') if word.is_none() => return Err(ONE_PROGRAM.into()),
            (None, '$') if chars.peek() == Some(&'(') => return Err(ONE_PROGRAM.into()),
            (None, '\n') => {
                out.extend(word.take());
                if chars.clone().any(|c| !c.is_whitespace()) {
                    return Err("Paste one command at a time.".into());
                }
            }
            (None, c) if c.is_whitespace() => out.extend(word.take()),
            (None, c) => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err("A quotation mark in this command is not closed. Copy the whole line again.".into());
    }
    out.extend(word);
    Ok(out)
}

/// JSON as people paste it: with comments, with a comma too many, or without the outer brackets.
pub(crate) fn json(text: &str) -> Result<Value, String> {
    let clean = plain_json(text);
    let clean = clean.trim().trim_end_matches(',');
    serde_json::from_str(clean)
        .or_else(|e| if clean.starts_with('"') { serde_json::from_str(&format!("{{{clean}}}")) } else { Err(e) })
        .map_err(|e| format!("This JSON has a mistake in line {}. Copy the whole block again, with every bracket.", e.line().max(1)))
}

fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_text = false;
    while let Some(c) = chars.next() {
        if in_text {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_text = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => {
                in_text = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => while chars.next_if(|c| *c != '\n').is_some() {},
            '/' if chars.peek() == Some(&'*') => {
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            '}' | ']' => {
                let kept = out.trim_end().len();
                if out[..kept].ends_with(',') {
                    out.truncate(kept - 1);
                }
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

/// The value of one top-level key of a YAML file: nested maps, lists and plain values. Anything
/// else in the file is passed over, and a block Eva cannot read gives nothing.
pub(crate) fn yaml_part(text: &str, key: &str) -> Option<Value> {
    let mut lines = text.lines().skip_while(|l| l.strip_prefix(key).is_none_or(|rest| rest.trim() != ":"));
    lines.next()?;
    let block: Vec<(usize, &str)> = lines
        .map(|l| (l.len() - l.trim_start_matches(' ').len(), l.trim()))
        .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'))
        .take_while(|(indent, l)| *indent > 0 || l.starts_with("- "))
        .collect();
    let mut at = 0;
    Some(yaml_block(&block, &mut at))
}

fn yaml_block(lines: &[(usize, &str)], at: &mut usize) -> Value {
    let Some(&(indent, first)) = lines.get(*at) else { return Value::Null };
    if first == "-" || first.starts_with("- ") {
        let mut list = Vec::new();
        while let Some((_, item)) = lines.get(*at).filter(|(i, l)| *i == indent && l.starts_with('-')) {
            *at += 1;
            list.push(yaml_value(item[1..].trim()));
        }
        return Value::Array(list);
    }
    let mut map = Map::new();
    while let Some((_, line)) = lines.get(*at).filter(|(i, _)| *i == indent) {
        *at += 1;
        let Some((name, value)) = line.split_once(": ").or_else(|| Some((line.strip_suffix(':')?, ""))) else { continue };
        let deeper = lines.get(*at).is_some_and(|(i, l)| *i > indent || (*i == indent && l.starts_with("- ")));
        let value = if value.trim().is_empty() && deeper { yaml_block(lines, at) } else { yaml_value(value.trim()) };
        map.insert(name.trim_matches(['"', '\'']).to_string(), value);
    }
    // Lines that are indented in a way Eva does not follow belong to nothing.
    while lines.get(*at).is_some_and(|(i, _)| *i > indent) {
        *at += 1;
    }
    Value::Object(map)
}

fn yaml_value(text: &str) -> Value {
    if let Some(quoted) = ['"', '\''].iter().find_map(|q| text.strip_prefix(*q)?.strip_suffix(*q)) {
        return Value::String(quoted.to_string());
    }
    if let Some(items) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        return Value::Array(items.split(',').map(str::trim).filter(|t| !t.is_empty()).map(yaml_value).collect());
    }
    match text.split(" #").next().unwrap_or("").trim() {
        "" | "~" | "null" | "{}" => Value::Null,
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        other => Value::String(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_command_line_keeps_quotes_and_refuses_a_shell() {
        assert_eq!(words(r#"npx -y "a b" 'c"d' --x="1 2""#).unwrap(), ["npx", "-y", "a b", "c\"d", "--x=1 2"]);
        assert_eq!(words("npx -y \\\n  server-demo").unwrap(), ["npx", "-y", "server-demo"]);
        assert_eq!(words(r"C:\tools\server.exe --stdio").unwrap(), [r"C:\tools\server.exe", "--stdio"]);
        for line in ["npx a | sh", "npx a && rm b", "npx a; b", "npx $(b)", "npx a > c", "npx a\nnpx b", "npx \"a"] {
            assert!(words(line).is_err(), "{line}");
        }
    }

    #[test]
    fn json_from_a_readme_needs_no_repair_by_hand() {
        let whole = json!({"mcpServers":{"demo":{"url":"https://example.com/mcp"}}});
        assert_eq!(json("{\"mcpServers\": {\"demo\": {\"url\": \"https://example.com/mcp\",},}, }").unwrap(), whole);
        assert_eq!(json("// yours\n\"mcpServers\": {\"demo\": /* here */ {\"url\": \"https://example.com/mcp\"}},").unwrap(), whole);
        assert!(json("{\"mcpServers\": {").unwrap_err().contains("bracket"));
    }

    #[test]
    fn the_plain_part_of_yaml_is_read_and_the_rest_is_left_alone() {
        let text = "model: demo\nmcp_servers:\n  # mine\n  docs:\n    url: \"https://example.com/mcp\"\n    enabled: true\n  files:\n    command: npx\n    args: [\"-y\", server-files]\n    env:\n      A_KEY: secret\n  tail:\n    command: uvx\n    args:\n      - one\n      - two\nother:\n  x: 1\n";
        assert_eq!(yaml_part(text, "mcp_servers").unwrap(), json!({
            "docs": {"url": "https://example.com/mcp", "enabled": true},
            "files": {"command": "npx", "args": ["-y", "server-files"], "env": {"A_KEY": "secret"}},
            "tail": {"command": "uvx", "args": ["one", "two"]},
        }));
        assert!(yaml_part(text, "servers").is_none());
    }
}
