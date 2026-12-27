//! Simple LaTeX math and symbol conversion for terminal prose.
//! Recognises common symbols (`\times`, `\rightarrow`, Greek letters, relations) and simple
//! `$...$` formulas with superscripts/subscripts (`$x^2$`, `$a_{i+1}$`), leaving prices (`$5`)
//! and complex expressions untouched.

/// Convert a single LaTeX command name (without the leading `\`) to its Unicode symbol.
pub(super) fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        // Operators & relations
        "times" => "×",
        "div" => "÷",
        "cdot" => "·",
        "pm" => "±",
        "mp" => "∓",
        "le" | "leq" => "≤",
        "ge" | "geq" => "≥",
        "ne" | "neq" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "sim" => "∼",
        "simeq" => "≃",
        "propto" => "∝",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "sqrt" => "√",
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "in" => "∈",
        "notin" => "∉",
        "subset" => "⊂",
        "supset" => "⊃",
        "subseteq" => "⊆",
        "supseteq" => "⊇",
        "cup" => "∪",
        "cap" => "∩",
        "emptyset" | "varnothing" => "∅",
        "forall" => "∀",
        "exists" => "∃",
        "neg" | "lnot" => "¬",
        "land" | "wedge" => "∧",
        "lor" | "vee" => "∨",
        "oplus" => "⊕",
        "otimes" => "⊗",
        "perp" => "⊥",
        "parallel" => "∥",
        "angle" => "∠",
        "degree" => "°",
        "therefore" => "∴",
        "because" => "∵",
        "ldots" | "dots" => "…",
        "cdots" => "⋯",
        // Arrows
        "to" | "rightarrow" => "→",
        "leftarrow" | "gets" => "←",
        "leftrightarrow" => "↔",
        "uparrow" => "↑",
        "downarrow" => "↓",
        "mapsto" => "↦",
        "longrightarrow" => "⟶",
        "longleftarrow" => "⟵",
        "Rightarrow" | "implies" => "⇒",
        "Leftarrow" => "⇐",
        "Leftrightarrow" | "iff" => "⇔",
        // Greek letters
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" | "vartheta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        _ => return None,
    })
}

fn superscript(c: char) -> Option<char> {
    Some(match c {
        '0' => '⁰',
        '1' => '¹',
        '2' => '²',
        '3' => '³',
        '4' => '⁴',
        '5' => '⁵',
        '6' => '⁶',
        '7' => '⁷',
        '8' => '⁸',
        '9' => '⁹',
        '+' => '⁺',
        '-' => '⁻',
        '=' => '⁼',
        '(' => '⁽',
        ')' => '⁾',
        'n' => 'ⁿ',
        'i' => 'ⁱ',
        _ => return None,
    })
}

fn subscript(c: char) -> Option<char> {
    Some(match c {
        '0' => '₀',
        '1' => '₁',
        '2' => '₂',
        '3' => '₃',
        '4' => '₄',
        '5' => '₅',
        '6' => '₆',
        '7' => '₇',
        '8' => '₈',
        '9' => '₉',
        '+' => '₊',
        '-' => '₋',
        '=' => '₌',
        '(' => '₍',
        ')' => '₎',
        'a' => 'ₐ',
        'e' => 'ₑ',
        'h' => 'ₕ',
        'i' => 'ᵢ',
        'j' => 'ⱼ',
        'k' => 'ₖ',
        'l' => 'ₗ',
        'm' => 'ₘ',
        'n' => 'ₙ',
        'o' => 'ₒ',
        'p' => 'ₚ',
        'r' => 'ᵣ',
        's' => 'ₛ',
        't' => 'ₜ',
        'u' => 'ᵤ',
        'v' => 'ᵥ',
        'x' => 'ₓ',
        _ => return None,
    })
}

/// Try to convert a standalone `\command` at the start of `rest` (starts with `\`).
/// Returns `Some((unicode, bytes_used))` if recognised, `None` otherwise.
pub(super) fn bare_command(rest: &str) -> Option<(&'static str, usize)> {
    let after = rest.strip_prefix('\\')?;
    let len = after.bytes().take_while(u8::is_ascii_alphabetic).count();
    if len == 0 {
        return None;
    }
    let sym = symbol(&after[..len])?;
    Some((sym, 1 + len))
}

/// Try to render the inside of a `$...$` formula into clean Unicode.
/// Returns `None` if the formula contains anything we cannot convert cleanly (so it stays verbatim).
pub(super) fn render_formula(src: &str) -> Option<String> {
    if src.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(src.len());
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                let after = &src[i + 1..];
                if after.starts_with([',', ';', ':', ' ']) {
                    out.push(' ');
                    i += 2;
                    continue;
                }
                let len = after.bytes().take_while(u8::is_ascii_alphabetic).count();
                if len == 0 {
                    return None;
                }
                let name = &after[..len];
                if let Some(sym) = symbol(name) {
                    out.push_str(sym);
                    i += 1 + len;
                } else {
                    return None;
                }
            }
            b'^' | b'_' => {
                let is_sup = bytes[i] == b'^';
                i += 1;
                let (arg, next) = take_script_arg(src, i)?;
                if arg.is_empty() {
                    return None;
                }
                for ch in arg.chars() {
                    let mapped = if is_sup { superscript(ch) } else { subscript(ch) }?;
                    out.push(mapped);
                }
                i = next;
            }
            b'{' | b'}' => return None,
            _ => {
                let ch = src[i..].chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    Some(out)
}

fn take_script_arg(src: &str, i: usize) -> Option<(&str, usize)> {
    let rest = src.get(i..)?;
    if let Some(after) = rest.strip_prefix('{') {
        let close = after.find('}')?;
        let inner = &after[..close];
        if inner.contains(['{', '\\']) {
            return None;
        }
        Some((inner, i + 1 + close + 1))
    } else {
        let ch = rest.chars().next()?;
        if matches!(ch, '\\' | '{' | '}' | ' ') {
            return None;
        }
        Some((&rest[..ch.len_utf8()], i + ch.len_utf8()))
    }
}

/// Whether `inner` between `$` and `$` looks like a real math formula rather than prose between prices.
pub(super) fn looks_like_math(inner: &str) -> bool {
    if inner.is_empty() || inner.starts_with(char::is_whitespace) || inner.ends_with(char::is_whitespace) {
        return false;
    }
    // `$5`..`$10` prose like `5 and ` is already rejected above; also reject pure currency amounts like `$5.00`
    // unless there is a math operator/symbol/script/letter.
    inner.bytes().any(|b| matches!(b, b'\\' | b'^' | b'_' | b'+' | b'-' | b'=' | b'<' | b'>') || b.is_ascii_alphabetic())
}
