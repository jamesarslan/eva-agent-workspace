//! The effort level that a person means by a word such as "extra high", and the one a model takes
//! instead of it. An unknown word is never an error: the model then keeps its usual level.

use eva_router::{clamp_effort, EFFORT_LEVELS};

/// Words a person uses for a level, without spaces and signs. The longest come first, because
/// "extra high" also ends in "high".
const WORDS: [(&str, &[&str]); 5] = [
    ("xhigh", &["extrahigh", "veryhigh", "xtrahigh", "ultrahigh", "xhigh"]),
    ("max", &["maximum", "maximal", "highest", "ultra", "max"]),
    ("medium", &["moderate", "balanced", "average", "medium", "normal", "middle", "mid"]),
    ("low", &["minimal", "minimum", "lowest", "light", "quick", "none", "low", "off"]),
    ("high", &["strong", "deep", "hard", "high"]),
];
/// What stands around the level: "xhigh thinking", "effort: low".
const AROUND: [&str; 6] = ["thinking", "reasoning", "effort", "level", "mode", "with"];

fn plain(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// The level that these words name, and nothing else.
pub(crate) fn understood(words: &str) -> Option<&'static str> {
    let text: String = plain(words).into_iter().filter(|w| !AROUND.contains(&w.as_str())).collect();
    WORDS.iter().find(|(_, words)| words.contains(&text.as_str())).map(|(level, _)| *level)
}

/// A model with a level behind its name, as in "gemini 4 neon xhigh": both parts.
pub(crate) fn split(words: &str) -> (String, Option<&'static str>) {
    let all: Vec<&str> = words.split_whitespace().collect();
    // "extra high" and "xhigh thinking" are two words. The longest ending that is a level counts.
    let ends = (1..all.len()).filter(|at| all.len() - at <= 3);
    for at in ends {
        if let Some(level) = understood(&all[at..].join(" ")) {
            return (all[..at].join(" "), Some(level));
        }
    }
    (words.trim().to_string(), None)
}

/// The level that a model with these `levels` takes for `wanted`: the same one, or else the nearest
/// weaker one. Empty when the model has no levels, so nothing is asked for.
pub(crate) fn taken(levels: &[String], wanted: &str) -> &'static str {
    let known: Vec<&'static str> = EFFORT_LEVELS.into_iter().filter(|level| levels.iter().any(|l| l == level)).collect();
    clamp_effort(&known, wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_is_understood_in_the_words_of_a_person() {
        for (words, level) in [
            ("xhigh", "xhigh"), ("Extra high", "xhigh"), ("x-high thinking", "xhigh"), ("very high", "xhigh"),
            ("max", "max"), ("maximum effort", "max"), ("high", "high"), ("Medium", "medium"), ("low", "low"),
            ("reasoning level: low", "low"),
        ] {
            assert_eq!(understood(words), Some(level), "{words}");
        }
        for words in ["", "effort", "neon", "highland", "as you like"] {
            assert_eq!(understood(words), None, "{words}");
        }
    }

    #[test]
    fn a_level_behind_the_name_of_a_model_is_split_off() {
        assert_eq!(split("gemini 4 neon xhigh"), ("gemini 4 neon".into(), Some("xhigh")));
        assert_eq!(split("Gemini 4 Neon with extra high"), ("Gemini 4 Neon".into(), Some("xhigh")));
        assert_eq!(split("gemini 4 neon"), ("gemini 4 neon".into(), None));
        assert_eq!(split("max"), ("max".into(), None), "a name alone stays a name");
    }

    #[test]
    fn a_model_gets_the_nearest_level_it_takes() {
        let levels = |all: &[&str]| all.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        let neon = levels(&["low", "medium", "high", "xhigh"]);
        assert_eq!(taken(&neon, "xhigh"), "xhigh");
        assert_eq!(taken(&neon, "max"), "xhigh");
        assert_eq!(taken(&levels(&["low", "high", "default"]), "medium"), "low");
        assert_eq!(taken(&levels(&["high", "max"]), "low"), "high");
        assert_eq!(taken(&[], "high"), "", "a model without levels is not asked for one");
    }
}
