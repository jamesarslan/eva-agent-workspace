//! Finds what looks like a password, key or token in a text. This is the broad check: every name
//! next to a value counts.

/// Byte span of a detected secret or credential in text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretSpan {
    pub start: usize,
    pub end: usize,
    pub kind: &'static str,
    pub label: &'static str,
}

fn is_boundary_before(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let b = bytes[idx - 1];
    !b.is_ascii_alphanumeric() && b != b'_' && b != b'-'
}

fn token_tail_bytes(rest: &str, allow_dot: bool, allow_slash: bool) -> usize {
    let mut len = 0usize;
    for ch in rest.chars() {
        if ch.is_ascii_alphanumeric()
            || ch == '_'
            || ch == '-'
            || (allow_dot && ch == '.')
            || (allow_slash && (ch == '/' || ch == '+'))
        {
            len += ch.len_utf8();
        } else {
            break;
        }
    }
    len
}

fn is_secret_lock(text: &str) -> bool {
    let Some(body) = text.strip_prefix("$$").and_then(|v| v.strip_suffix(":L$$")) else {
        return false;
    };
    let Some((kind, id)) = body.rsplit_once('_') else { return false };
    !kind.is_empty() && kind.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
        && id.len() == 8 && id.bytes().all(|c| c.is_ascii_hexdigit())
}

fn is_placeholder_value(val: &str) -> bool {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return true;
    }
    if is_secret_lock(trimmed)
        || trimmed.starts_with("${")
        || trimmed.starts_with('<')
        || (trimmed.starts_with('{') && trimmed[1..].trim_end_matches('}').chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        || trimmed.starts_with("[REDACTED")
        || trimmed.chars().all(|c| c == '*' || c == '•' || c == '.')
    {
        return true;
    }
    if trimmed.starts_with('$') && trimmed[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "redacted" | "changeme" | "example" | "placeholder" | "none" | "null" | "false" | "true"
    )
}

/// Where a hidden value already stands in the text.
pub fn lock_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut locks = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = text[pos..].find("$$") {
        let start = pos + rel;
        if let Some(end_rel) = text[start + 2..].find("$$") {
            let end = start + 2 + end_rel + 2;
            if end - start <= 96 && is_secret_lock(&text[start..end]) {
                locks.push((start, end));
                pos = end;
                continue;
            }
        }
        pos = start + 2;
    }
    locks
}

fn inside_ranges(start: usize, end: usize, ranges: &[(usize, usize)]) -> bool {
    ranges.iter().any(|&(rs, re)| start >= rs && end <= re)
}

/// Find non-overlapping byte spans of secrets, API keys, tokens, and inline credentials.
pub fn find_secret_spans(text: &str) -> Vec<SecretSpan> {
    let mut spans: Vec<SecretSpan> = Vec::new();
    let bytes = text.as_bytes();
    let locked = lock_ranges(text);

    // 1. PEM private key blocks (handles RSA, EC, OPENSSH, generic PRIVATE KEY).
    let mut scan_pos = 0usize;
    while let Some(rel) = text[scan_pos..].find("-----BEGIN ") {
        let start = scan_pos + rel;
        let after_begin = &text[start + "-----BEGIN ".len()..];
        let Some(nl_or_header_end) = after_begin.find("-----") else {
            break;
        };
        let header_kind = &after_begin[..nl_or_header_end];
        if header_kind.contains("PRIVATE KEY") && !header_kind.contains('\n') {
            let body_start = start + "-----BEGIN ".len() + nl_or_header_end + "-----".len();
            let end = if let Some(end_rel) = text[body_start..].find("-----END ") {
                let end_hdr = body_start + end_rel + "-----END ".len();
                if let Some(close_rel) = text[end_hdr..].find("-----") {
                    end_hdr + close_rel + "-----".len()
                } else {
                    text.len()
                }
            } else {
                text[body_start..]
                    .find("\n\n")
                    .map(|p| body_start + p)
                    .unwrap_or(text.len())
            };
            let label = if header_kind.contains("RSA") {
                "RSA private key block detected"
            } else {
                "Private key block detected"
            };
            spans.push(SecretSpan {
                start,
                end,
                kind: "PRIVATE_KEY",
                label,
            });
            scan_pos = end;
            continue;
        }
        scan_pos = start + "-----BEGIN ".len();
    }

    // 2. Bearer JWT and raw JWT headers.
    for (pat, kind, label) in [
        ("Bearer eyJ", "JWT", "JWT Bearer token detected"),
        ("eyJhbGciOi", "JWT", "Raw JWT token detected"),
    ] {
        let mut pos = 0usize;
        while let Some(rel) = text[pos..].find(pat) {
            let start = pos + rel;
            let token_offset = if pat.starts_with("Bearer ") {
                start + "Bearer ".len()
            } else {
                start
            };
            let tail_len = token_tail_bytes(&text[token_offset..], true, false);
            let end = token_offset + tail_len;
            let token_str = &text[token_offset..end];
            if token_str.matches('.').count() >= 2 && tail_len >= 16 {
                spans.push(SecretSpan {
                    start,
                    end,
                    kind,
                    label,
                });
                pos = end;
            } else {
                pos = start + pat.len();
            }
        }
    }

    // Opaque HTTP bearer tokens need not be JWTs.
    let lower = text.to_ascii_lowercase();
    for (start, _) in lower.match_indices("bearer") {
        let separator = start + "bearer".len();
        if !is_boundary_before(bytes, start) || !matches!(bytes.get(separator), Some(b' ' | b'\t')) {
            continue;
        }
        let tail = text[separator..].trim_start_matches([' ', '\t']);
        let offset = text.len() - tail.len();
        let n = token_tail_bytes(tail, true, true);
        if n >= 12 && !tail.starts_with("eyJ") && !is_placeholder_value(&tail[..n]) {
            spans.push(SecretSpan {
                start: offset,
                end: offset + n,
                kind: "BEARER_TOKEN",
                label: "Bearer token detected",
            });
        }
    }

    // 3. Prefixed provider tokens and API keys.
    struct PrefixRule {
        prefix: &'static str,
        min_tail: usize,
        allow_dot: bool,
        require_boundary: bool,
        kind: &'static str,
        label: &'static str,
    }
    const PREFIX_RULES: &[PrefixRule] = &[
        PrefixRule { prefix: "xai-", min_tail: 20, allow_dot: false, require_boundary: true, kind: "XAI_KEY", label: "xAI API key detected" },
        PrefixRule { prefix: "sk-or-v1-", min_tail: 8, allow_dot: false, require_boundary: true, kind: "OPENROUTER_KEY", label: "OpenRouter API key detected" },
        PrefixRule { prefix: "sk-ant-", min_tail: 8, allow_dot: false, require_boundary: true, kind: "ANTHROPIC_KEY", label: "Anthropic API key detected" },
        PrefixRule { prefix: "sk-proj-", min_tail: 10, allow_dot: false, require_boundary: true, kind: "OPENAI_KEY", label: "OpenAI API key detected" },
        PrefixRule { prefix: "sk-svcacct-", min_tail: 10, allow_dot: false, require_boundary: true, kind: "OPENAI_KEY", label: "OpenAI service account key detected" },
        PrefixRule { prefix: "sk-live-", min_tail: 10, allow_dot: false, require_boundary: true, kind: "API_KEY", label: "Live secret key detected" },
        PrefixRule { prefix: "sk-test", min_tail: 10, allow_dot: false, require_boundary: true, kind: "API_KEY", label: "API secret key (sk-) detected" },
        PrefixRule { prefix: "sk-", min_tail: 16, allow_dot: false, require_boundary: true, kind: "API_KEY", label: "API secret key (sk-) detected" },
        PrefixRule { prefix: "AIza", min_tail: 20, allow_dot: false, require_boundary: true, kind: "GOOGLE_KEY", label: "Google / Vertex API key (AIza) detected" },
        PrefixRule { prefix: "ya29.", min_tail: 20, allow_dot: true, require_boundary: true, kind: "GOOGLE_OAUTH", label: "Google OAuth access token detected" },
        PrefixRule { prefix: "github_pat_", min_tail: 8, allow_dot: false, require_boundary: true, kind: "GITHUB_TOKEN", label: "GitHub fine-grained PAT detected" },
        PrefixRule { prefix: "ghp_", min_tail: 6, allow_dot: false, require_boundary: true, kind: "GITHUB_TOKEN", label: "GitHub Personal Access Token (ghp_) detected" },
        PrefixRule { prefix: "gho_", min_tail: 16, allow_dot: false, require_boundary: true, kind: "GITHUB_TOKEN", label: "GitHub OAuth token detected" },
        PrefixRule { prefix: "ghu_", min_tail: 16, allow_dot: false, require_boundary: true, kind: "GITHUB_TOKEN", label: "GitHub user token detected" },
        PrefixRule { prefix: "ghs_", min_tail: 16, allow_dot: false, require_boundary: true, kind: "GITHUB_TOKEN", label: "GitHub installation token detected" },
        PrefixRule { prefix: "ghr_", min_tail: 16, allow_dot: false, require_boundary: true, kind: "GITHUB_TOKEN", label: "GitHub refresh token detected" },
        PrefixRule { prefix: "glpat-", min_tail: 16, allow_dot: false, require_boundary: true, kind: "GITLAB_TOKEN", label: "GitLab Personal Access Token detected" },
        PrefixRule { prefix: "hf_", min_tail: 16, allow_dot: false, require_boundary: true, kind: "HF_TOKEN", label: "Hugging Face API token detected" },
        PrefixRule { prefix: "xoxb-", min_tail: 3, allow_dot: false, require_boundary: true, kind: "SLACK_TOKEN", label: "Slack bot token (xoxb-) detected" },
        PrefixRule { prefix: "xoxp-", min_tail: 3, allow_dot: false, require_boundary: true, kind: "SLACK_TOKEN", label: "Slack user token (xoxp-) detected" },
        PrefixRule { prefix: "xoxa-", min_tail: 8, allow_dot: false, require_boundary: true, kind: "SLACK_TOKEN", label: "Slack app token detected" },
        PrefixRule { prefix: "xoxr-", min_tail: 8, allow_dot: false, require_boundary: true, kind: "SLACK_TOKEN", label: "Slack refresh token detected" },
        PrefixRule { prefix: "xoxs-", min_tail: 8, allow_dot: false, require_boundary: true, kind: "SLACK_TOKEN", label: "Slack session token detected" },
        PrefixRule { prefix: "sk_live_", min_tail: 16, allow_dot: false, require_boundary: true, kind: "STRIPE_KEY", label: "Stripe live secret key detected" },
        PrefixRule { prefix: "rk_live_", min_tail: 16, allow_dot: false, require_boundary: true, kind: "STRIPE_KEY", label: "Stripe live restricted key detected" },
        PrefixRule { prefix: "sk_test_", min_tail: 16, allow_dot: false, require_boundary: true, kind: "STRIPE_KEY", label: "Stripe test key detected" },
        PrefixRule { prefix: "rk_test_", min_tail: 16, allow_dot: false, require_boundary: true, kind: "STRIPE_KEY", label: "Stripe restricted test key detected" },
        PrefixRule { prefix: "whsec_", min_tail: 16, allow_dot: false, require_boundary: true, kind: "STRIPE_WEBHOOK", label: "Stripe webhook secret detected" },
        PrefixRule { prefix: "npm_", min_tail: 20, allow_dot: false, require_boundary: true, kind: "NPM_TOKEN", label: "npm access token detected" },
        PrefixRule { prefix: "SG.", min_tail: 24, allow_dot: true, require_boundary: true, kind: "SENDGRID_KEY", label: "SendGrid API key detected" },
        PrefixRule { prefix: "AKIA", min_tail: 0, allow_dot: false, require_boundary: true, kind: "AWS_KEY", label: "AWS Access Key prefix (AKIA) detected" },
        PrefixRule { prefix: "ASIA", min_tail: 16, allow_dot: false, require_boundary: true, kind: "AWS_KEY", label: "AWS temporary access key (ASIA) detected" },
    ];

    for rule in PREFIX_RULES {
        let mut pos = 0usize;
        while let Some(rel) = text[pos..].find(rule.prefix) {
            let start = pos + rel;
            if rule.require_boundary && !is_boundary_before(bytes, start) {
                pos = start + rule.prefix.len();
                continue;
            }
            let tail_start = start + rule.prefix.len();
            let tail_len = token_tail_bytes(&text[tail_start..], rule.allow_dot, false);
            if tail_len >= rule.min_tail {
                let end = tail_start + tail_len;
                if rule.prefix == "SG." && !text[tail_start..end].contains('.') {
                    pos = start + rule.prefix.len();
                    continue;
                }
                if (rule.prefix == "AKIA" || rule.prefix == "ASIA")
                    && tail_len > 0
                    && !text[tail_start..end]
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                {
                    // Legacy test might pass bare `AKIA`; ignore normal lowercase English words like AKIA_foo.
                    let upper_digits: usize = text[tail_start..]
                        .chars()
                        .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                        .map(|c| c.len_utf8())
                        .sum();
                    if rule.prefix == "ASIA" && upper_digits < rule.min_tail {
                        pos = start + rule.prefix.len();
                        continue;
                    }
                    let adjusted_end = tail_start + upper_digits;
                    spans.push(SecretSpan {
                        start,
                        end: adjusted_end,
                        kind: rule.kind,
                        label: rule.label,
                    });
                    pos = adjusted_end.max(tail_start);
                    continue;
                }
                spans.push(SecretSpan {
                    start,
                    end,
                    kind: rule.kind,
                    label: rule.label,
                });
                pos = end.max(tail_start);
            } else {
                pos = start + rule.prefix.len();
            }
        }
    }

    // Telegram bot tokens: `<bot id>:A` and usually 34 more characters. Web addresses put `bot` in front.
    for (colon, _) in text.match_indices(":A") {
        let digits = bytes[..colon].iter().rev().take_while(|b| b.is_ascii_digit()).count();
        let id = colon - digits;
        let start = if text[..id].ends_with("bot") { id - "bot".len() } else { id };
        let tail = token_tail_bytes(&text[colon + 1..], false, false);
        if (5..=16).contains(&digits) && tail > 30 && is_boundary_before(bytes, start) {
            spans.push(SecretSpan {
                start,
                end: colon + 1 + tail,
                kind: "TELEGRAM_TOKEN",
                label: "Telegram bot token detected",
            });
        }
    }

    // 4. Embedded URL credentials: scheme://user:password@host
    let mut url_pos = 0usize;
    while let Some(rel) = text[url_pos..].find("://") {
        let scheme_sep = url_pos + rel + 3;
        let line_end = text[scheme_sep..]
            .find(['\n', '\r'])
            .map(|p| scheme_sep + p)
            .unwrap_or(text.len());
        let line_slice = &text[scheme_sep..line_end];
        if let Some(at_rel) = line_slice.find('@') {
            let auth = &line_slice[..at_rel];
            if !auth.chars().any(|c| c.is_whitespace() || c == '/' || c == '\\') {
                if let Some(colon_rel) = auth.find(':') {
                    let pass = &auth[colon_rel + 1..];
                    if pass.len() >= 8 && !is_placeholder_value(pass) {
                        let p_start = scheme_sep + colon_rel + 1;
                        let p_end = scheme_sep + at_rel;
                        spans.push(SecretSpan {
                            start: p_start,
                            end: p_end,
                            kind: "URL_SECRET",
                            label: "Embedded URL password detected",
                        });
                    }
                }
            }
        }
        url_pos = scheme_sep;
    }

    // 5. Inline key-value credentials (password=, password:, passwd=, api_key=, secret_key=, access_token=, etc.).
    // ASCII-only lowercasing preserves the byte offsets, including non-ASCII text.
    scan_inline_kv_spans(text, &lower, &mut spans);

    // Remove spans inside existing $$...$$ lock placeholders, then sort and deduplicate overlaps.
    spans.retain(|s| s.end > s.start && !inside_ranges(s.start, s.end, &locked));
    spans.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| b.end.cmp(&a.end)));

    let mut merged: Vec<SecretSpan> = Vec::with_capacity(spans.len());
    for sp in spans {
        if let Some(last) = merged.last() {
            if sp.start < last.end {
                continue;
            }
        }
        merged.push(sp);
    }
    merged
}

fn scan_inline_kv_spans(text: &str, lower: &str, spans: &mut Vec<SecretSpan>) {
    const KV_KEYS: &[(&str, usize, &str)] = &[
        ("password", 1, "Possible inline password literal detected"),
        ("passwd", 1, "Possible inline password literal detected"),
        ("api_key", 8, "Possible inline API key literal detected"),
        ("secret_key", 8, "Possible inline secret key literal detected"),
        ("access_token", 8, "Possible inline access token literal detected"),
        ("auth_token", 8, "Possible inline auth token literal detected"),
        ("client_secret", 8, "Possible inline client secret literal detected"),
    ];
    for &(pat, min_len, label) in KV_KEYS {
        for (start, _) in lower.match_indices(pat) {
            // Accept quoted JSON keys and spaces around the separator.
            let bytes = text.as_bytes();
            let mut separator = start + pat.len();
            if matches!(bytes.get(separator), Some(b'"' | b'\'')) {
                separator += 1;
            }
            while matches!(bytes.get(separator), Some(b' ' | b'\t')) {
                separator += 1;
            }
            if !matches!(bytes.get(separator), Some(b'=' | b':')) {
                continue;
            }
            let mut val_start = separator + 1;
            while matches!(bytes.get(val_start), Some(b' ' | b'\t')) {
                val_start += 1;
            }
            // Pretty-printed JSON and quoted configuration values may wrap
            // after the separator. Never consume a free-form following line.
            if matches!(bytes.get(val_start), Some(b'\r' | b'\n')) {
                let next = text[val_start..].trim_start_matches([' ', '\t', '\r', '\n']);
                if !next.starts_with(['"', '\'']) {
                    continue;
                }
                val_start = text.len() - next.len();
            }
            let quote = text
                .as_bytes()
                .get(val_start)
                .copied()
                .filter(|&b| b == b'"' || b == b'\'');
            if quote.is_some() {
                val_start += 1;
            }
            let mut val_end = val_start;
            while val_end < text.len() {
                let b = text.as_bytes()[val_end];
                if let Some(q) = quote {
                    if b == b'\\' && val_end + 1 < text.len() {
                        val_end += 2;
                        continue;
                    }
                    if b == q || b == b'\n' || b == b'\r' {
                        break;
                    }
                } else if b.is_ascii_whitespace() || b == b';' || b == b',' || b == b'"' || b == b'\'' {
                    break;
                }
                val_end += 1;
            }
            // Walk back/forward only on valid char boundaries.
            if text.is_char_boundary(val_start) && text.is_char_boundary(val_end) {
                let raw_val = &text[val_start..val_end];
                if raw_val.len() >= min_len && !is_placeholder_value(raw_val) {
                    spans.push(SecretSpan {
                        start: val_start,
                        end: val_end,
                        kind: "INLINE_SECRET",
                        label,
                    });
                } else if min_len == 1 && raw_val.is_empty() && !text[separator + 1..].trim_start().starts_with("$$") {
                    // Legacy bare `password=` with trailing space counts as a detection span over the key marker.
                    let end = separator + 1;
                    spans.push(SecretSpan {
                        start,
                        end,
                        kind: "INLINE_SECRET",
                        label,
                    });
                }
            }
        }
    }
}
