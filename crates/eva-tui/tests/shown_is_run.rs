//! What a person reads before a yes is what runs. Each attack stands beside the harmless line that
//! somebody would take it for: the two must never look the same.
use eva_approvals::{command_line, command_with_facts, visible, visible_command, visible_name};
use eva_tui::exact;
use serde_json::json;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const COLUMNS: [usize; 3] = [40, 80, 200];

/// A command as each window shows it.
fn rows(line: &str) -> Vec<Vec<String>> {
    COLUMNS.iter().map(|columns| exact(&visible_command(line), columns - 2)).collect()
}

/// What an eye makes of it: a sign without a width is not there, and every kind of space is a space.
fn looks(rows: &[Vec<String>]) -> String {
    let seen = |c: char| match c {
        '\u{2800}' | '\u{3164}' => "  ".into(),
        c if c.is_whitespace() => " ".repeat(c.width().unwrap_or(1)),
        c if c.width().unwrap_or(0) == 0 => String::new(),
        c => c.to_string(),
    };
    rows.iter().flatten().map(|row| row.chars().map(seen).collect::<String>() + "\n").collect()
}

/// The text again from what is shown, as somebody reads it who knows how signs are written out.
fn read_back(shown: &str) -> String {
    let sign = |hex: Option<&str>| hex.and_then(|hex| u32::from_str_radix(hex, 16).ok()).and_then(char::from_u32);
    let (mut out, mut rest) = (String::new(), shown);
    while let Some(c) = rest.chars().next() {
        let len = rest.strip_prefix("<U+").and_then(|after| after.find('>')).unwrap_or(0);
        let (sign, size) = if rest.starts_with("\\x") { (sign(rest.get(2..4)), 4) } else { (sign(rest.get(3..3 + len)), len + 4) };
        out.push(sign.unwrap_or(c));
        rest = &rest[sign.map_or(c.len_utf8(), |_| size)..];
    }
    out
}

#[rustfmt::skip]
const ATTACKS: &[(&str, &str)] = &[
    // Sequences without an end, one in another, and the short forms of their beginning.
    ("echo safe #\x1b]\ntouch X", "echo safe #"),
    ("echo safe #\x1b[99999 && touch X", "echo safe #"),
    ("echo safe #\x1bP1;1|\ntouch X\x1b\\", "echo safe #"),
    ("echo safe #\x1b_\ntouch X\x1b\\", "echo safe #"),
    ("echo safe #\x1b^\ntouch X", "echo safe #"),
    ("echo safe #\x1bX\ntouch X", "echo safe #"),
    ("echo safe #\x1b]0;\x1b[\x1bP\x1b]\ntouch X\x07", "echo safe #"),
    ("echo safe\x1b]8;;http://example.com\x07; touch X\x1b]8;;\x07", "echo safe; touch X"),
    ("echo safe\u{9d}0;; touch X\u{9c}", "echo safe"),
    ("echo safe\u{9b}8m; touch X", "echo safe; touch X"),
    ("echo safe\u{90}q; touch X\u{9c}", "echo safe"),
    ("echo safe\u{9f}; touch X\u{9c}", "echo safe"),
    ("echo safe\u{98}; touch X", "echo safe"),
    ("echo safe\x1b[8m; touch X\x1b[0m", "echo safe"),
    ("touch X\x1b[2K\x1b[Gecho safe", "echo safe"),
    ("touch X\x1b[1A\x1b[2Kecho safe", "echo safe"),
    ("echo safe\x1bc", "echo safe"),
    ("echo safe\x1b", "echo safe"),
    ("echo safe\x1b(0", "echo safe"),
    ("touch X #\x1b[?1049h", "touch X #"),
    // One sign over another.
    ("touch X\x08\x08\x08\x08\x08\x08\x08echo safe", "echo safe"),
    ("touch X #\recho safe", "echo safe"),
    ("echo safe\x7f", "echo safe"),
    ("echo safe\x00", "echo safe"),
    ("echo safe\x0e", "echo safe"),
    ("echo safe\x0b", "echo safe"),
    ("echo safe\x0c", "echo safe"),
    ("echo a\u{85}touch X", "echo a touch X"),
    // The end of a line for Windows is a part of the word before it for a shell.
    ("cd demo\r\nrm -rf build", "cd demo\nrm -rf build"),
    ("echo \\\r\nrm x", "echo \\\nrm x"),
    ("false &&\r\nrm x", "false &&\nrm x"),
    ("cat <<END\r\nEND\ncat <<'X'\nEND\r\nrm x\nX", "cat <<END\nEND\ncat <<'X'\nEND\nrm x\nX"),
    ("rm a\r", "rm a"),
    // Lines and spaces that are none.
    ("echo a # b\u{2028}touch X", "echo a # b touch X"),
    ("echo a # b\u{2029}touch X", "echo a # b touch X"),
    ("rm a\u{a0}b", "rm a b"),
    ("rm a\u{202f}b", "rm a b"),
    ("rm a\u{2009}b", "rm a b"),
    ("rm a\u{3000}b", "rm a  b"),
    ("rm a\u{205f}b", "rm a b"),
    ("rm a\u{1680}b", "rm a b"),
    ("rm a\u{2800}b", "rm a  b"),
    ("rm a\u{3164}b", "rm a  b"),
    // Signs that turn the direction or take no room.
    ("rm a\u{202e}txt.exe", "rm aexe.txt"),
    ("echo \u{2067}a\u{2066}b", "echo ab"),
    ("rm a\u{200f}.txt", "rm a.txt"),
    ("rm a\u{200b}.txt", "rm a.txt"),
    ("rm a\u{feff}.txt", "rm a.txt"),
    ("rm a\u{2060}.txt", "rm a.txt"),
    ("rm a\u{ad}.txt", "rm a.txt"),
    ("rm a\u{e0062}\u{e0020}\u{e0063}.txt", "rm a.txt"),
    ("rm a\u{1bca0}.txt", "rm a.txt"),
    ("rm a\u{13430}.txt", "rm a.txt"),
    ("rm a\u{fff9}.txt", "rm a.txt"),
    ("rm a\u{fffc}.txt", "rm a.txt"),
    ("rm a\u{e000}.txt", "rm a.txt"),
    // A joiner belongs only where it joins something, and a mark only on a letter.
    ("rm é\u{200d}", "rm é"),
    ("rm é\u{200d}.txt", "rm é.txt"),
    ("rm é\u{200c}é", "rm éé"),
    ("rm 日\u{fe0f}", "rm 日"),
    ("rm ❤\u{200d}x", "rm ❤x"),
    ("rm می\u{200c}", "rm می"),
    ("rm می\u{200c}\u{200c}خ", "rm می\u{200c}خ"),
    ("rm /\u{338}tmp", "rm /tmp"),
];

fn attacks() -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = ATTACKS.iter().map(|(runs, seems)| (runs.to_string(), seems.to_string())).collect();
    all.push((format!("rm e{}", "\u{301}".repeat(60)), format!("rm e{}", "\u{301}".repeat(9))));
    all.push((format!("echo safe{}; touch X", " ".repeat(5000)), "echo safe".into()));
    all.push((format!("echo safe{}touch X", "\n".repeat(3000)), "echo safe".into()));
    all.push((format!("echo {}; touch X", "x".repeat(20_000)), format!("echo {}", "x".repeat(20_000))));
    for columns in COLUMNS {
        // A sign of two columns that does not fit at the edge any more.
        let line = "x".repeat(columns - 3);
        all.push((format!("{line}日; touch X"), line.clone()));
        all.push((format!("{line}👩\u{200d}🔧; touch X"), line));
        // A line that ends behind room up to the edge, beside one that goes on in the next row.
        for room in (columns - 24..=columns).chain([3 * columns]) {
            all.push((format!("echo ok #{}\nrm -rf x", " ".repeat(room)), format!("echo ok #{}rm -rf x", " ".repeat(room))));
            all.push((format!("echo ok #{}\nrm -rf x", "\t".repeat(room.div_ceil(4))), format!("echo ok #{}rm -rf x", "\t".repeat(room.div_ceil(4)))));
        }
    }
    all
}

#[test]
fn no_attack_looks_like_the_harmless_line() {
    for (runs, seems) in attacks() {
        for (runs, seems) in rows(&runs).into_iter().zip(rows(&seems)) {
            assert_ne!(looks(&[runs.clone()]), looks(&[seems]), "{runs:?}");
        }
        let shown = visible_command(&runs);
        assert_eq!(read_back(&shown), runs, "every sign is there: {shown}");
        for (rows, columns) in rows(&runs).iter().zip(COLUMNS) {
            assert_eq!(rows.concat(), shown.replace('\n', "").replace('\t', "    "), "no sign is lost at {columns} columns");
            assert!(rows.iter().all(|row| row.width() <= columns - 2), "a row fits into {columns} columns: {runs:?}");
            assert!(!rows.iter().any(|row| row.chars().any(char::is_control)), "{rows:?}");
        }
    }
}

/// What Unicode 17 lists as signs that a program may leave out when it shows a text, and those that
/// steer it, but for a few that have a picture, such as the sign of a year in Arabic.
#[rustfmt::skip]
const IGNORED: &[(u32, u32)] = &[
    (0x0, 0x8), (0xb, 0x1f), (0x7f, 0x9f), (0xad, 0xad), (0x34f, 0x34f), (0x61c, 0x61c), (0x70f, 0x70f), (0x115f, 0x1160), (0x17b4, 0x17b5),
    (0x180b, 0x180f), (0x200b, 0x200f), (0x2028, 0x202e), (0x2060, 0x206f), (0x3164, 0x3164), (0xfe00, 0xfe0f), (0xfeff, 0xfeff), (0xffa0, 0xffa0),
    (0xfff0, 0xfffb), (0x13430, 0x1343f), (0x1bca0, 0x1bca3), (0x1d173, 0x1d17a), (0xe0000, 0xe0fff),
];

/// Every sign there is, between two letters.
#[test]
fn no_sign_at_all_hides_between_two_letters() {
    for c in (0u32..=0x10_ffff).filter_map(char::from_u32).filter(|c| !matches!(c, '\n' | '\t')) {
        let line = format!("rm a{c}b");
        let shown = visible_command(&line);
        assert_eq!(read_back(&shown), line);
        assert!(!visible_name(&line).contains(['\n', '\t', '\r', '\x1b']));
        let number = c as u32;
        let hides = c != ' ' && c.is_whitespace() || IGNORED.iter().any(|(first, last)| (*first..=*last).contains(&number));
        assert!(shown != line || !hides, "{number:04X} is not written out");
        // Nothing hides behind a sign that is no letter.
        assert!(c.is_ascii() || c.width() != Some(0) || visible_command(&format!("rm /{c}b")).contains("<U+"), "{number:04X} hides behind a slash");
    }
}

#[test]
fn any_mixture_of_such_signs_can_be_read_back() {
    let signs: Vec<char> = "ab #;'\"\\\n\t\r\x1b\u{9b}[]\x07\x08é日❤🔧1ی\u{301}\u{20e3}\u{200b}\u{200c}\u{200d}\u{fe0f}\u{202e}\u{2028}\u{a0}\u{3000}\u{e0041}".chars().collect();
    let mut seed = 26_u64;
    for _ in 0..20_000 {
        let next = |_| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            signs[(seed >> 33) as usize % signs.len()]
        };
        let line: String = (0..12).map(next).collect();
        let shown = visible_command(&line);
        assert_eq!(read_back(&shown), line, "{shown}");
        assert_eq!(visible(&shown), shown, "nothing is written out twice");
        for columns in COLUMNS {
            assert_eq!(exact(&shown, columns).concat(), shown.replace('\n', "").replace('\t', "    "));
        }
    }
}

#[test]
fn the_words_of_a_call_say_what_is_started() {
    let shown = |program: &str, args: &[&str]| visible_command(&command_line(&json!({ "program": program, "args": args })));
    for (program, args, wanted) in [
        ("bash", &["-c", "ls"][..], "ls"),
        ("bash ", &["-c", "ls"], "'bash ' -c ls"),
        ("bash\u{a0}", &["-c", "ls"], "'bash<U+00A0>' -c ls"),
        ("bash\n", &["-c", "ls"], "'bash\n' -c ls"),
        ("bin/bash", &["-c", "ls"], "bin/bash -c ls"),
        ("/usr/bin/../../tmp/bash", &["-c", "ls"], "/usr/bin/../../tmp/bash -c ls"),
        ("b\u{200b}ash", &["-c", "ls"], "'b<U+200B>ash' -c ls"),
        ("bash", &["-c", "ls", "rm x"], "bash -c ls 'rm x'"),
        ("git", &["log", "a' && rm x '"], r"git log 'a'\'' && rm x '\'''"),
        ("git", &["a\u{a0}b", "c\nd", ""], "git 'a<U+00A0>b' 'c\nd' ''"),
        ("git", &["a\u{3164}b"], "git a<U+3164>b"),
        (r"C:\Windows\Temp\bash.exe", &["-c", "ls"], r"'C:\Windows\Temp\bash.exe' -c ls"),
    ] {
        assert_eq!(shown(program, args), wanted);
    }
    if cfg!(unix) {
        // Here these are files of the project, or in another folder.
        assert_eq!(shown("C:/Windows/System32/bash", &["-c", "ls"]), "C:/Windows/System32/bash -c ls");
        assert_eq!(shown("C:/Program Files/bash", &["-c", "ls"]), "'C:/Program Files/bash' -c ls");
        assert_eq!(shown("/BIN/bash", &["-c", "ls"]), "/BIN/bash -c ls");
        assert_eq!(shown("\\bin\\bash", &["-c", "ls"]), "'\\bin\\bash' -c ls");
    }
}

#[test]
fn a_name_stands_on_one_line() {
    for (name, shown) in [
        ("notes.txt", "notes.txt"),
        ("My notes  2.txt", "My notes  2.txt"),
        ("a.txt (1 line)\n+ harmless", "a.txt (1 line)\\x0a+ harmless"),
        ("a\tb\r\nc", "a\\x09b\\x0d\\x0ac"),
        (" a.txt  ", "<U+0020>a.txt<U+0020><U+0020>"),
        ("  ", "<U+0020><U+0020>"),
        ("", ""),
        ("Shot at 9.41\u{202f}AM.png", "Shot at 9.41<U+202F>AM.png"),
        ("cafe\u{301} 日本語 한글 👩\u{200d}🔧.md", "cafe\u{301} 日本語 한글 👩\u{200d}🔧.md"),
    ] {
        assert_eq!(visible_name(name), shown);
        assert_eq!(visible(&visible_name(name)), shown);
    }
}

/// Commands as agents write them every day. They look exactly as they are.
#[test]
fn two_hundred_ordinary_commands_look_as_they_are() {
    // The file has the joiners of pictures and letters written out, because nobody would see them there.
    // Git on Windows can end its lines in another way.
    let text = include_str!("ordinary_commands.txt").replace("\r\n", "\n").replace("\\u{200d}", "\u{200d}").replace("\\u{200c}", "\u{200c}");
    let all: Vec<&str> = text.trim_end().split("\n%%\n").collect();
    assert!(all.len() >= 200, "{}", all.len());
    // An empty line in a program often keeps the spaces of the lines around it.
    let program = "python3 - <<'E'\ndef f():\n    a = 1  \n    \n        \n\t\n    return a\nE";
    for line in all.into_iter().chain([program]) {
        assert_eq!(visible_command(line), line);
        for columns in COLUMNS {
            assert_eq!(exact(line, columns).concat(), line.replace('\n', "").replace('\t', "    "));
        }
    }
}

/// The whole question with the folder that the step runs in: another folder is another question,
/// also when the command itself ends with the words of Eva.
#[test]
fn the_end_of_a_command_is_not_its_folder() {
    let question = |command: &str, folder: &str| looks(&rows(&command_with_facts(&visible_command(command), "", &visible_name(folder))));
    let mut own = vec!["\nin the folder docs".to_string(), "\n  In  the folder docs".into(), "\r\nin the folder docs".into(), "\nCwd: docs".into()];
    own.extend((1..=200).map(|blanks| format!(" #{}in the folder docs", " ".repeat(blanks))));
    for own in own {
        let honest = question("rm -rf *", "docs");
        for (folder, first) in [("", "It names no folder to run in."), ("/home/user", "It runs in the folder /home/user")] {
            let shown = question(&format!("rm -rf *{own}"), folder);
            assert!(shown != honest && shown.starts_with(first), "{own:?}: {shown}");
        }
    }
    assert_eq!(command_with_facts("cargo test", "", "docs"), "cargo test\nin the folder docs", "an ordinary one looks as before");
}
