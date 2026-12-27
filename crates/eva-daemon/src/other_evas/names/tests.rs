use super::*;
use crate::other_evas::test_kit::eva;

const BOX: &str = "demo@192.0.2.10";
const STUDIO: &str = "demo@192.0.2.11";

/// gpu-box, also "big one", and studio, also "attic".
fn two() -> (tempfile::TempDir, AppState) {
    let (dir, st) = eva();
    let saved = machines(&st.db.data_dir());
    saved.save("gpu-box", BOX).unwrap();
    saved.save("studio", STUDIO).unwrap();
    saved.set_nicknames(BOX, vec!["big one".into()]).unwrap();
    saved.set_nicknames(STUDIO, vec!["attic".into()]).unwrap();
    (dir, st)
}

fn asked(text: &str) -> Asked {
    Asked { text: text.into(), agent: "eva".into(), native: true, pasted: Vec::new(), without: Vec::new() }
}

/// The names that count and the ones that are only offered.
fn seen(st: &AppState, asked: &Asked) -> (Vec<String>, Vec<String>, String) {
    let answer = marked(asked, &called(&machines(&st.db.data_dir())), OtherComputers::Work);
    let of = |sure: bool| {
        let marks = answer["marks"].as_array().unwrap().iter().filter(|mark| mark["sure"] == sure);
        marks.map(|mark| format!("{}={}", mark["word"].as_str().unwrap(), mark["name"].as_str().unwrap())).collect()
    };
    (of(true), of(false), answer["linked"].as_str().unwrap().into())
}

#[tokio::test]
async fn a_plain_word_never_counts_by_itself() {
    let (_dir, st) = two();
    // Ordinary messages. Some have the plain names of the computers, none means one for sure.
    for text in [
        "Book the studio for Friday", "The studio called back", "Is the photo studio open?", "studio", "Studio light or daylight?",
        "Write to the studio manager", "A studio apartment in the city", "The attic needs a new roof", "Clean the attic", "attic insulation prices",
        "Compare studio monitors", "What does a dance studio cost?", "Studio, kitchen and bath", "He has a studio.", "my studio's website",
        "Rename studio to workshop", "The word studio has six letters", "Which studio made this film?", "Look in the attic for the box", "Paint the attic white",
        "Buy a big box", "one big one-off payment", "The bigone file", "A gpu and a box", "Is this box big?",
        "What is a gpu?", "Move the box to the left", "gpu_box is a variable", "Fix gpu-boxes in the text", "mygpu-box is another name",
        "Open gpu-box.example.com", "ssh gpu-box:22", "Read gpu-box/notes.txt", "Mail demo@gpu-box", "Look at https://gpu-box/status",
        "Run `ssh gpu-box`", "The log says \"gpu-box is down\"", "He wrote “ask the big one”", "> gpu-box is down\nWhat does this mean?", "```\nping gpu-box\n```\nExplain this",
    ] {
        let (sure, offered, linked) = seen(&st, &asked(text));
        assert!(sure.is_empty(), "{text}: {sure:?}");
        assert_eq!(linked == text, offered.is_empty(), "{text}: {linked}");
        assert_eq!(linked.matches("](").count(), linked.matches("&maybe=1)").count(), "{linked}");
    }
}

#[tokio::test]
async fn a_name_that_nobody_writes_by_chance_and_one_with_a_sign_count() {
    let (_dir, st) = two();
    let id = eva_machines::identifier(BOX).unwrap();
    for (text, word) in [
        ("What runs on gpu-box?", "gpu-box"), ("On GPU-Box, run the tests.", "GPU-Box"), ("Ask the big one to build it", "big one"),
        ("(@gpu-box) is it on?", "gpu-box"), ("gpu-box: run the tests", "gpu-box"), ("Is gpu-box's disk full", "gpu-box"),
        ("Don't use this one, it's gpu-box", "gpu-box"), ("Say `ls` on gpu-box", "gpu-box"),
    ] {
        let (sure, offered, linked) = seen(&st, &asked(text));
        assert_eq!((sure, offered.len()), (vec![format!("{word}=gpu-box")], 0), "{text}");
        let (link, named) = (format!("[{word}](#/machines?id={id})"), format!("@{word}"));
        let before = if text.contains(&named) { named } else { word.to_string() };
        assert_eq!(linked, text.replace(&before, &link), "{text}");
    }
    // Only the first of several, and every computer.
    let (sure, _, linked) = seen(&st, &asked("Copy from gpu-box to @studio. Then stop gpu-box."));
    assert_eq!(sure, ["gpu-box=gpu-box", "studio=studio"]);
    assert_eq!((linked.matches("#/machines?id=").count(), linked.ends_with("Then stop gpu-box.")), (2, true));
    // A mention that stands there already is left alone.
    let twice = seen(&st, &asked(&linked));
    assert!(twice.0 == ["gpu-box=gpu-box"] && twice.2.matches("](").count() == 3, "{twice:?}");
}

#[tokio::test]
async fn a_plain_word_is_offered_and_the_owner_can_make_it_count() {
    let (_dir, st) = two();
    let text = "Is the build done in the Studio? The studio was slow.";
    let id = eva_machines::identifier(STUDIO).unwrap();
    let guess = text.replacen("Studio", &format!("[Studio](#/machines?id={id}&maybe=1)"), 1);
    assert_eq!(seen(&st, &asked(text)), (vec![], vec!["Studio=studio".into()], guess.clone()));
    // An agent without a way there hears nothing of it.
    let off = marked(&asked(text), &called(&machines(&st.db.data_dir())), OtherComputers::Off);
    assert_eq!(off["linked"], text);
    let mut db = st.db.clone();
    (db.mentions, db.reaches) = (true, OtherComputers::Work);
    let read = db.text_with_mentions("open", &guess);
    assert!(read.contains("The message may mean the person's computer studio") && read.contains("only if that fits the message"), "{read}");
    machines(&st.db.data_dir()).name_is_sure(STUDIO, "studio").unwrap();
    assert_eq!(seen(&st, &asked(text)).0, ["Studio=studio"]);
    assert!(seen(&st, &asked("Clean the attic")).0.is_empty(), "only this name");
    assert!(machines(&st.db.data_dir()).name_is_sure(STUDIO, "kitchen").is_err());
    // The person took the mark away.
    assert_eq!(seen(&st, &Asked { without: vec!["studio".into()], ..asked(text) }), (vec![], vec![], text.into()));
}

#[tokio::test]
async fn pasted_text_is_left_alone_wherever_it_stands() {
    let (_dir, st) = two();
    // The bow counts as two for JavaScript.
    let text = "🎀 On gpu-box: error at gpu-box in line 3";
    let paste = "error at gpu-box in line 3";
    let from = text[..text.find(paste).unwrap()].encode_utf16().count();
    let both = Asked { pasted: vec![(from, from + paste.len())], ..asked(text) };
    assert!(seen(&st, &both).2.ends_with(&format!("): {paste}")));
    let all = Asked { pasted: vec![(0, text.encode_utf16().count())], ..asked(text) };
    assert!(seen(&st, &all).0.is_empty());
}

#[tokio::test]
async fn a_nickname_belongs_to_one_computer() {
    let (_dir, st) = two();
    let saved = machines(&st.db.data_dir());
    let set = |target: &str, names: &[&str]| saved.set_nicknames(target, names.iter().map(|n| n.to_string()).collect()).map_err(|e| e.to_string());
    assert!(set(BOX, &["Attic"]).unwrap_err().contains("studio is called"));
    assert!(set(BOX, &["studio"]).is_err() && set(BOX, &["here"]).is_err());
    assert!(set(BOX, &["a", "b"]).is_err() && set(BOX, &["x](y"]).is_err());
    assert!(set(BOX, &["one two", "two three", "three four", "four five"]).unwrap_err().contains("at most 3"));
    set(BOX, &[" Big   One ", "big one", ""]).unwrap();
    assert_eq!(saved.system(BOX).unwrap().nicknames, ["Big One"]);
    assert_eq!(by_name(&saved, "BIG ONE").unwrap().target, BOX);
    assert_eq!(by_name(&saved, "Studio").unwrap().target, STUDIO);
    // One that is saved later under the nickname of another takes nothing away and gets nothing.
    saved.save("attic", "demo@192.0.2.12").unwrap();
    assert!(by_name(&saved, "attic").is_none());
}

#[tokio::test]
async fn the_model_reads_one_line_and_what_it_may_do() {
    let (_dir, st) = two();
    let saved = machines(&st.db.data_dir());
    saved.set_eva_seen(BOX, true).unwrap();
    saved.set_eva_told(BOX, Told { can: vec![], free_work: false, tools: vec!["OMP".into(), "Claude Code".into()] }).unwrap();
    let id = eva_machines::identifier(BOX).unwrap();
    let mut db = st.db.clone();
    db.mentions = true;
    let message = format!("What runs on [gpu-box](#/machines?id={id})?");
    let read = |db: &EvaDb| db.text_with_mentions("open", &message);
    db.reaches = OtherComputers::Work;
    let text = read(&db);
    assert_eq!(text, format!("{message}\n\nMentioned computer gpu-box (also big one); runs Eva, OMP, Claude Code. You may look and work there with look_on_computer and work_on_computer."));
    db.reaches = OtherComputers::Off;
    assert!(read(&db).ends_with("You cannot reach it from here."));
    // It says how long it is at most, and nothing when the computer is gone.
    saved.set_eva_told(BOX, Told { can: vec![], free_work: false, tools: vec!["A program with a long name".into(); 30] }).unwrap();
    assert!(quote(&db, &id, OtherComputers::Work, false).split_whitespace().count() <= WORDS);
    assert_eq!(quote(&db, "0123456789abcdef", OtherComputers::Work, false), "The mentioned computer is not saved any more.");
}

#[tokio::test]
async fn a_nickname_that_is_its_own_name_changes_nothing_and_no_new_name_is_somebodys_nickname() {
    let (_dir, st) = two();
    let saved = machines(&st.db.data_dir());
    saved.set_nicknames(BOX, vec!["GPU-box".into(), "big one".into()]).unwrap();
    assert_eq!(saved.system(BOX).unwrap().nicknames, ["big one"]);
    assert!(saved.add_new("Attic", "demo@192.0.2.12").unwrap_err().to_string().contains("studio has the nickname"));
    assert!(saved.rename(BOX, "attic").unwrap_err().to_string().contains("studio has the nickname"));
    saved.rename(STUDIO, "attic").unwrap();
    // Now it is both, from an Eva that did not look.
    assert_eq!(by_name(&saved, "attic").unwrap().target, STUDIO);
}
