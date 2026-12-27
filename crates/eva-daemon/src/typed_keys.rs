//! Keys in a person's own words. The rules stand in `eva_agent::secrets`; here they are held to the
//! same examples as the message box.

#[cfg(test)]
pub(crate) mod tests {
    use eva_agent::secrets::typed_keys as find;

    /// Values of the forms real services use, put together here so that no scan takes them for real.
    fn value(name: &str) -> Option<String> {
        let mix = |len: usize, set: &str| {
            let set: Vec<char> = set.chars().collect();
            let mut seed = 20_261_222_u64;
            (0..len).map(|_| {
                seed = (seed * 1_103_515_245 + 12_345) % (1 << 31);
                set[(seed >> 16) as usize % set.len()]
            }).collect::<String>()
        };
        let letters = "AbCdEfGhJkLmNpQrStUvWxYz";
        Some(match name {
            "brave" => made_up_brave_key(),
            "wordy" => ["demo", "made", "up", "key", "000"].join("-"),
            "mixed32" => mix(32, &format!("{letters}23456789a")),
            "letters24" => mix(24, letters),
            "base64" => format!("{}+{}/{}=", mix(20, "a1B2c3D4e5F6g7"), mix(12, "Q9w8E7r6T5"), mix(10, "z1X2c3V4b5")),
            "hex32" => mix(32, "0a1b2c3d4e5f6789"),
            "sha40" => mix(40, "94767e1f0a2b3c5d8"),
            "sha64" | "hex64" => mix(64, "94767e1f0a2b3c5d8"),
            "uuid" => ["650178eb", "9565", "4d24", "be08", "a604f78eac02"].join("-"),
            _ => return None,
        })
    }

    pub(crate) fn made_up_brave_key() -> String {
        ["BSA", "k3Jd8Qm2", "Xz7Lp4Wn9R", "t5Vb6Hc1Yf"].concat()
    }

    /// The text with its made-up values, and where they are.
    fn filled(line: &str) -> (String, Vec<(usize, usize)>) {
        let (mut out, mut places, mut rest) = (String::new(), Vec::new(), line);
        while let Some(open) = rest.find('{') {
            let close = rest[open..].find('}').map(|n| open + n);
            let put = close.and_then(|close| Some((close, value(&rest[open + 1..close])?)));
            out.push_str(&rest[..open]);
            let Some((close, put)) = put else {
                out.push('{');
                rest = &rest[open + 1..];
                continue;
            };
            places.push((out.len(), out.len() + put.len()));
            out.push_str(&put);
            rest = &rest[close + 1..];
        }
        (out + rest, places)
    }

    fn table() -> serde_json::Value {
        serde_json::from_str(include_str!("../../eva-web/tests/fixtures/typed-keys.json")).unwrap()
    }

    #[test]
    fn keys_in_a_persons_words_are_found_and_normal_words_are_not() {
        let table = table();
        let lines = |name: &str| table[name].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect::<Vec<_>>();
        let hidden = |text: &str| {
            let sure = crate::evidence_gate::find_secret_spans(text);
            let taken: Vec<_> = sure.iter().map(|s| (s.start, s.end)).collect();
            let mut all = [sure, find(text, &taken)].concat();
            all.sort_by_key(|s| s.start);
            all
        };
        let mut wrong = Vec::new();
        for line in lines("keys") {
            let (text, places) = filled(&line);
            assert!(!places.is_empty(), "{line}");
            let found = hidden(&text);
            let covered = |(from, to): &(usize, usize)| found.iter().any(|s| s.start <= *from && s.end >= *to);
            let only = found.iter().all(|s| places.iter().any(|(from, to)| s.end > *from && s.start < *to));
            if !places.iter().all(covered) || !only {
                wrong.push(format!("not hidden, or too much: {line} {found:?}"));
            }
        }
        for line in lines("plain") {
            let (text, _) = filled(&line);
            for span in hidden(&text) {
                wrong.push(format!("hidden without a reason: {line} -> {}", &text[span.start..span.end]));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
