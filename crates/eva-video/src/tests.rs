use super::*;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::time::Duration;

fn cell(name: &[u8; 4], content: &[u8]) -> Vec<u8> {
    [&(content.len() as u32 + 8).to_be_bytes()[..], name, content].concat()
}

/// A film with a picture track and, when asked, a sound track.
fn film(brand: &[u8; 4], seconds: u32, sound: bool, turned: bool) -> Vec<u8> {
    let mut head = vec![0; 100];
    head[12..16].copy_from_slice(&1000u32.to_be_bytes());
    head[16..20].copy_from_slice(&(seconds * 1000).to_be_bytes());
    let mut track = vec![0; 84];
    let matrix: [u32; 2] = if turned { [0, 0x10000] } else { [0x10000, 0] };
    track[40..44].copy_from_slice(&matrix[0].to_be_bytes());
    track[44..48].copy_from_slice(&matrix[1].to_be_bytes());
    track[76..80].copy_from_slice(&(640u32 << 16).to_be_bytes());
    track[80..84].copy_from_slice(&(360u32 << 16).to_be_bytes());
    let media = |kind: &[u8; 4]| cell(b"mdia", &cell(b"hdlr", &[&[0; 8][..], kind, &[0; 12]].concat()));
    let mut movie = cell(b"mvhd", &head);
    movie.extend(cell(b"trak", &[cell(b"tkhd", &track), media(b"vide")].concat()));
    if sound {
        movie.extend(cell(b"trak", &media(b"soun")));
    }
    [cell(b"ftyp", &[&brand[..], &[0; 4], b"isom"].concat()), cell(b"mdat", &[7; 50]), cell(b"moov", &movie)].concat()
}

fn element(name: &[u8], content: &[u8]) -> Vec<u8> {
    [name, &(content.len() as u64 | 1 << 56).to_be_bytes(), content].concat()
}

fn web_film(length: bool) -> Vec<u8> {
    let mut info = element(&[0x2a, 0xd7, 0xb1], &1_000_000u32.to_be_bytes());
    if length {
        info.extend(element(&[0x44, 0x89], &12_500f64.to_be_bytes()));
    }
    let picture = element(&[0xe0], &[element(&[0xb0], &1280u16.to_be_bytes()), element(&[0xba], &720u16.to_be_bytes())].concat());
    let tracks = [
        element(&[0xae], &[element(&[0x83], &[1]), picture].concat()),
        element(&[0xae], &element(&[0x83], &[2])),
    ].concat();
    let content = [element(&[0x15, 0x49, 0xa9, 0x66], &info), element(&[0x16, 0x54, 0xae, 0x6b], &tracks), element(&[0x1f, 0x43, 0xb6, 0x75], &[0; 9])].concat();
    // A recording made in a browser does not know its size in advance.
    let open = [&[0x18, 0x53, 0x80, 0x67][..], &[0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], &content].concat();
    [element(&[0x1a, 0x45, 0xdf, 0xa3], &element(&[0x42, 0x82], b"webm")), open].concat()
}

fn saved(folder: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = folder.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn a_video_is_known_by_its_first_bytes() {
    assert_eq!(Kind::of(&film(b"isom", 1, false, false)), Some(Kind::Mp4));
    assert_eq!(Kind::of(&film(b"mp42", 1, false, false)), Some(Kind::Mp4));
    assert_eq!(Kind::of(&film(b"qt  ", 1, false, false)), Some(Kind::Mov));
    assert_eq!(Kind::of(&web_film(true)), Some(Kind::WebM));
    for other in [b"heic", b"avif", b"M4A ", b"mif1"] {
        assert_eq!(Kind::of(&film(other, 1, false, false)), None, "{other:?}");
    }
    let matroska = element(&[0x1a, 0x45, 0xdf, 0xa3], &element(&[0x42, 0x82], b"matroska"));
    for other in [&matroska[..], b"#EXTM3U\nhttp://example.com/a.ts", b"", b"\x89PNG\r\n\x1a\n", b"\0\0\0\x18ftyp"] {
        assert_eq!(Kind::of(other), None);
    }
}

#[test]
fn length_size_and_sound_are_read_without_a_program() {
    let dir = tempfile::tempdir().unwrap();
    let read = |bytes: &[u8]| facts(&saved(dir.path(), "a", bytes));
    let expected = Facts { seconds: Some(437.0), width: 640, height: 360, sound: true };
    assert_eq!(read(&film(b"isom", 437, true, false)), Some(expected.clone()));
    assert_eq!(read(&film(b"qt  ", 437, true, true)), Some(Facts { width: 360, height: 640, ..expected.clone() }));
    assert_eq!(read(&film(b"isom", 0, false, false)), Some(Facts { seconds: None, sound: false, ..expected }));
    let web = Facts { seconds: Some(12.5), width: 1280, height: 720, sound: true };
    assert_eq!(read(&web_film(true)), Some(web.clone()));
    assert_eq!(read(&web_film(false)), Some(Facts { seconds: None, ..web }));
}

#[test]
fn a_damaged_file_is_refused_and_never_keeps_eva_busy() {
    let dir = tempfile::tempdir().unwrap();
    let whole = [film(b"isom", 9, true, false), web_film(true)];
    for film in &whole {
        for end in 0..film.len() - 1 {
            // Any answer is fine. It must come, and without a crash.
            let _ = facts(&saved(dir.path(), "cut", &film[..end]));
        }
        for at in 0..film.len() {
            let mut bent = film.clone();
            bent[at] ^= 0xff;
            let _ = facts(&saved(dir.path(), "bent", &bent));
        }
    }
    assert_eq!(facts(&saved(dir.path(), "text", b"not a video at all")), None);
}

/// Every program "works": the call is noted and the file it names last is made.
#[derive(Default)]
struct Fake {
    has: Vec<&'static str>,
    calls: Mutex<Vec<(String, Vec<String>)>>,
    refuse: Option<&'static str>,
    makes_nothing: bool,
}

impl Machine for Fake {
    fn program(&self, name: &str) -> Option<PathBuf> {
        self.has.contains(&name).then(|| Path::new("/tools").join(name))
    }

    fn run(&self, program: &Path, args: &[OsString], _: &AtomicBool) -> Result<Vec<u8>, Failed> {
        let name = program.file_name().unwrap().to_string_lossy().into_owned();
        let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        self.calls.lock().unwrap().push((name.clone(), args.clone()));
        if self.refuse.is_some_and(|word| args.iter().any(|a| a == word)) {
            return Err(Failed::NotDone("no".into()));
        }
        if name == "ffprobe" {
            return Ok(b"0.0,\n31.25\n30.9\nN/A\n".to_vec());
        }
        let made = match name.as_str() {
            "avconvert" => args[3].clone(),
            "qlmanage" => format!("{}.png", args[5]),
            _ => args.last().unwrap().clone(),
        };
        if !self.makes_nothing {
            std::fs::write(made, b"made").unwrap();
        }
        Ok(Vec::new())
    }
}

static GO: AtomicBool = AtomicBool::new(false);

fn kit(fake: Fake) -> (Arc<Fake>, Kit) {
    let fake = Arc::new(fake);
    (fake.clone(), Kit::find(fake).unwrap())
}

#[test]
fn ffmpeg_gets_the_kind_and_the_name_as_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let film = saved(dir.path(), "a b; $(rm -rf x) 'c'.mp4", &film(b"isom", 60, true, false));
    let (fake, kit) = kit(Fake { has: vec!["ffmpeg", "avconvert", "afconvert", "qlmanage"], ..Fake::default() });
    let part = Part { from: 61.5, to: 91.5 };
    let made = kit.smaller(&film, part, 480, 20_000_000, dir.path(), &GO).unwrap();
    assert_eq!(made, dir.path().join("part.mp4"));
    kit.picture(&film, 3.2, 768, dir.path(), &GO).unwrap();
    kit.sound(&film, part, dir.path(), &GO).unwrap();
    kit.wave(&film, dir.path(), &GO).unwrap();
    let calls = fake.calls.lock().unwrap();
    assert_eq!(calls.len(), 4);
    for (program, args) in calls.iter() {
        assert_eq!(program, "ffmpeg");
        let at = args.iter().position(|a| a == "-i").unwrap();
        assert_eq!(args[at + 1], film.to_string_lossy());
        let before = args[..at].join(" ");
        assert!(before.starts_with("-nostdin -loglevel error -y -protocol_whitelist file -f mov"), "{before}");
    }
    assert!(calls[0].1.join(" ").contains("-ss 61.500 -t 30.000 -i"));
    assert!(calls[1].1.join(" ").contains("-ss 3.200"));
    assert!(!calls[3].1.contains(&"-t".to_string()));
}

#[test]
fn a_build_without_the_usual_encoder_still_makes_a_smaller_copy() {
    let dir = tempfile::tempdir().unwrap();
    let film = saved(dir.path(), "a.webm", &web_film(true));
    let (fake, kit) = kit(Fake { has: vec!["ffmpeg"], refuse: Some("libx264"), ..Fake::default() });
    kit.smaller(&film, Part { from: 0.0, to: 10.0 }, 480, 5_000_000, dir.path(), &GO).unwrap();
    let calls = fake.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].1.join(" ").contains("-f matroska"));
    assert!(!calls[1].1.contains(&"libx264".to_string()));
}

#[test]
fn a_mac_without_ffmpeg_uses_its_own_tools() {
    let dir = tempfile::tempdir().unwrap();
    let mac = || Fake { has: vec!["avconvert", "afconvert", "qlmanage"], ..Fake::default() };
    let clip = saved(dir.path(), "a.mov", &film(b"qt  ", 60, true, false));
    let (fake, kit_) = kit(mac());
    let part = Part { from: 5.0, to: 8.0 };
    assert_eq!(kit_.smaller(&clip, part, 480, 5_000_000, dir.path(), &GO).unwrap(), dir.path().join("part.mov"));
    assert_eq!(kit_.picture(&clip, 5.0, 768, dir.path(), &GO).unwrap(), dir.path().join("at-5000.mov.png"));
    assert!(!dir.path().join("at-5000.mov").exists(), "the clip for the picture is removed");
    kit_.sound(&clip, part, dir.path(), &GO).unwrap();
    kit_.wave(&clip, dir.path(), &GO).unwrap();
    let used: Vec<_> = fake.calls.lock().unwrap().iter().map(|c| c.0.clone()).collect();
    assert_eq!(used, ["avconvert", "avconvert", "qlmanage", "avconvert", "afconvert"]);
    // They cannot open WebM, and Eva says so instead of trying.
    let web = saved(dir.path(), "a.webm", &web_film(true));
    let why = kit_.sound(&web, part, dir.path(), &GO).unwrap_err();
    assert!(why.to_string().contains("without ffmpeg"), "{why}");
    assert!(Kit::find(Arc::new(Fake { has: vec!["avconvert"], ..Fake::default() })).is_none());
}

#[test]
fn only_a_real_video_goes_to_a_program_and_an_empty_result_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, kit_) = kit(Fake { has: vec!["ffmpeg"], ..Fake::default() });
    let list = saved(dir.path(), "list.mp4", b"#EXTM3U\n#EXTINF:1,\nhttp://192.0.2.10/secret\n");
    assert!(kit_.sound(&list, Part { from: 0.0, to: 1.0 }, dir.path(), &GO).is_err());
    assert!(kit_.sound(Path::new("a.mp4"), Part { from: 0.0, to: 1.0 }, dir.path(), &GO).is_err());
    assert!(fake.calls.lock().unwrap().is_empty());
    let (_, empty) = kit(Fake { has: vec!["ffmpeg"], makes_nothing: true, ..Fake::default() });
    let clip = saved(dir.path(), "a.mp4", &film(b"isom", 60, false, false));
    assert!(empty.sound(&clip, Part { from: 0.0, to: 1.0 }, dir.path(), &GO).is_err());
}

#[test]
fn a_recording_without_a_length_is_measured() {
    let dir = tempfile::tempdir().unwrap();
    let clip = saved(dir.path(), "a.webm", &web_film(false));
    let (_, with) = kit(Fake { has: vec!["ffmpeg", "ffprobe"], ..Fake::default() });
    assert_eq!(with.facts(&clip, &GO).unwrap().seconds, Some(31.25));
    let (_, without) = kit(Fake { has: vec!["ffmpeg"], ..Fake::default() });
    assert_eq!(without.facts(&clip, &GO).unwrap().seconds, None);
}

#[cfg(unix)]
#[test]
fn a_program_ends_when_the_person_stops_or_the_time_is_up() {
    let run = |limit, stopped| {
        let start = std::time::Instant::now();
        let said = ThisComputer { limit }.run(Path::new("/bin/sleep"), &["20".into()], &AtomicBool::new(stopped));
        assert!(start.elapsed() < Duration::from_secs(10));
        said
    };
    assert_eq!(run(Duration::from_secs(60), true), Err(Failed::Stopped));
    assert_eq!(run(Duration::from_millis(50), false), Err(Failed::TooSlow));
    let echo = ThisComputer::default().run(Path::new("/bin/echo"), &["$HOME".into()], &GO).unwrap();
    assert_eq!(echo, b"$HOME\n");
}

/// With the programs of this computer: `EVA_VIDEO_FILE=/path cargo test -p eva-video real -- --ignored --nocapture`.
#[test]
#[ignore = "starts the programs of this computer"]
fn real_programs_prepare_a_real_file() {
    let file = PathBuf::from(std::env::var_os("EVA_VIDEO_FILE").unwrap());
    let here = Arc::new(ThisComputer::default());
    struct OnlyMac(Arc<ThisComputer>);
    impl Machine for OnlyMac {
        fn program(&self, name: &str) -> Option<PathBuf> {
            self.0.program(name).filter(|_| !name.starts_with("ff"))
        }
        fn run(&self, program: &Path, args: &[OsString], stop: &AtomicBool) -> Result<Vec<u8>, Failed> {
            self.0.run(program, args, stop)
        }
    }
    for kit in [Kit::find(here.clone()), Kit::find(Arc::new(OnlyMac(here)))].into_iter().flatten() {
        let dir = tempfile::tempdir().unwrap();
        let found = kit.facts(&file, &GO).unwrap();
        println!("{:?} {found:?}", kit.tools());
        let part = Part { from: 2.0, to: 8.0 };
        for made in [
            kit.smaller(&file, part, 480, 2_000_000, dir.path(), &GO),
            kit.picture(&file, 4.0, 512, dir.path(), &GO),
            kit.sound(&file, part, dir.path(), &GO),
            kit.wave(&file, dir.path(), &GO),
        ] {
            let made = made.unwrap();
            println!("  {} {} bytes {:?}", made.file_name().unwrap().to_string_lossy(), std::fs::metadata(&made).unwrap().len(), facts(&made));
        }
    }
}
