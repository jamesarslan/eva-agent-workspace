//! The languages that whisper knows, and the codes that people and browsers use for them.

/// Codes and names as in whisper.cpp. It answers with the name in small letters.
pub const ALL: &[(&str, &str)] = &[
    ("en", "English"), ("zh", "Chinese"), ("de", "German"), ("es", "Spanish"), ("ru", "Russian"), ("ko", "Korean"),
    ("fr", "French"), ("ja", "Japanese"), ("pt", "Portuguese"), ("tr", "Turkish"), ("pl", "Polish"), ("ca", "Catalan"),
    ("nl", "Dutch"), ("ar", "Arabic"), ("sv", "Swedish"), ("it", "Italian"), ("id", "Indonesian"), ("hi", "Hindi"),
    ("fi", "Finnish"), ("vi", "Vietnamese"), ("he", "Hebrew"), ("uk", "Ukrainian"), ("el", "Greek"), ("ms", "Malay"),
    ("cs", "Czech"), ("ro", "Romanian"), ("da", "Danish"), ("hu", "Hungarian"), ("ta", "Tamil"), ("no", "Norwegian"),
    ("th", "Thai"), ("ur", "Urdu"), ("hr", "Croatian"), ("bg", "Bulgarian"), ("lt", "Lithuanian"), ("la", "Latin"),
    ("mi", "Maori"), ("ml", "Malayalam"), ("cy", "Welsh"), ("sk", "Slovak"), ("te", "Telugu"), ("fa", "Persian"),
    ("lv", "Latvian"), ("bn", "Bengali"), ("sr", "Serbian"), ("az", "Azerbaijani"), ("sl", "Slovenian"), ("kn", "Kannada"),
    ("et", "Estonian"), ("mk", "Macedonian"), ("br", "Breton"), ("eu", "Basque"), ("is", "Icelandic"), ("hy", "Armenian"),
    ("ne", "Nepali"), ("mn", "Mongolian"), ("bs", "Bosnian"), ("kk", "Kazakh"), ("sq", "Albanian"), ("sw", "Swahili"),
    ("gl", "Galician"), ("mr", "Marathi"), ("pa", "Punjabi"), ("si", "Sinhala"), ("km", "Khmer"), ("sn", "Shona"),
    ("yo", "Yoruba"), ("so", "Somali"), ("af", "Afrikaans"), ("oc", "Occitan"), ("ka", "Georgian"), ("be", "Belarusian"),
    ("tg", "Tajik"), ("sd", "Sindhi"), ("gu", "Gujarati"), ("am", "Amharic"), ("yi", "Yiddish"), ("lo", "Lao"),
    ("uz", "Uzbek"), ("fo", "Faroese"), ("ht", "Haitian Creole"), ("ps", "Pashto"), ("tk", "Turkmen"), ("nn", "Nynorsk"),
    ("mt", "Maltese"), ("sa", "Sanskrit"), ("lb", "Luxembourgish"), ("my", "Myanmar"), ("bo", "Tibetan"), ("tl", "Tagalog"),
    ("mg", "Malagasy"), ("as", "Assamese"), ("tt", "Tatar"), ("haw", "Hawaiian"), ("ln", "Lingala"), ("ha", "Hausa"),
    ("ba", "Bashkir"), ("jw", "Javanese"), ("su", "Sundanese"), ("yue", "Cantonese"),
];

/// Other codes for the same language, as browsers and systems write them.
const OTHER: &[(&str, &str)] = &[("nb", "no"), ("iw", "he"), ("fil", "tl"), ("jv", "jw")];

/// Languages that put no space between words.
const NO_SPACES: &[&str] = &["zh", "yue", "ja", "th", "lo", "km", "my", "bo"];

/// Every language, with the code that the page has for it.
pub fn known() -> Vec<String> {
    let mut all: Vec<String> = ALL.iter().map(|(code, _)| for_the_page(code).into()).collect();
    all.sort();
    all
}

/// Only whisper writes Javanese like this.
fn for_the_page(code: &'static str) -> &'static str {
    if code == "jw" { "jv" } else { code }
}

/// The language without its region: `en` for `en-SE`.
fn base(code: &str) -> String {
    code.trim().split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase()
}

/// What whisper calls this language, or `None` when it does not know it.
pub fn for_whisper(code: &str) -> Option<&'static str> {
    let code = base(code);
    let code = OTHER.iter().find(|(there, _)| *there == code).map_or(code.as_str(), |(_, own)| own);
    ALL.iter().find(|(own, _)| *own == code).map(|(own, _)| *own)
}

/// The code for what whisper answered: a name such as `swedish`, or a code.
pub fn from_whisper(said: &str) -> Option<&'static str> {
    let said = said.trim();
    ALL.iter().find(|(code, name)| *code == said || name.eq_ignore_ascii_case(said)).map(|(code, _)| *code)
}

/// The list of a person without regions, doubles and languages that whisper does not know.
/// `None` when nothing is left, or more than `most`.
pub fn chosen(codes: &[String], most: usize) -> Option<Vec<String>> {
    let mut list: Vec<String> = Vec::new();
    for code in codes.iter().filter_map(|code| for_whisper(code)).map(for_the_page) {
        if !list.iter().any(|other| other == code) {
            list.push(code.into());
        }
    }
    (1..=most).contains(&list.len()).then_some(list)
}

/// What stands between two sentences.
pub(crate) fn space(code: &str) -> &'static str {
    if for_whisper(code).is_some_and(|code| NO_SPACES.contains(&code)) { "" } else { " " }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|code| code.to_string()).collect()
    }

    #[test]
    fn a_list_from_a_browser_becomes_short_codes() {
        assert_eq!(chosen(&list(&["en-SE", "sv_SE", "en", "gsw", "TR"]), 5), Some(list(&["en", "sv", "tr"])));
        assert_eq!(chosen(&list(&["nb-NO", "no"]), 5), Some(list(&["no"])), "one language under two codes");
        assert_eq!(chosen(&list(&["fil", "iw", "jv"]), 5), Some(list(&["tl", "he", "jv"])));
        assert_eq!(chosen(&list(&[]), 5), None);
        assert_eq!(chosen(&list(&["xx", ""]), 5), None);
        assert_eq!(chosen(&list(&["en", "sv", "tr", "de", "fr", "es"]), 5), None);
    }

    #[test]
    fn whisper_says_names_and_browsers_say_codes() {
        assert_eq!((from_whisper("swedish"), from_whisper("sv"), from_whisper("haitian creole")), (Some("sv"), Some("sv"), Some("ht")));
        assert_eq!((from_whisper("unknown"), from_whisper("")), (None, None));
        assert_eq!((for_whisper("nb-NO"), for_whisper("jv"), for_whisper("sv-SE"), for_whisper("auto")), (Some("no"), Some("jw"), Some("sv"), None));
        assert!(known().iter().all(|code| for_whisper(code).is_some()));
        assert_eq!(chosen(&known(), ALL.len()), Some(known()), "the page can choose each of them");
        assert_eq!(known().len(), ALL.len());
    }

    #[test]
    fn japanese_has_no_space_between_sentences() {
        assert_eq!((space("ja-JP"), space("sv"), space("")), ("", " ", " "));
    }
}
