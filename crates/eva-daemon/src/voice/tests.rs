use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use eva_catalog::DownloadError;
use eva_voice::fake::Server;
use eva_voice::files::{Computer, File, COHERE, LIBRARY, SMALL, TURBO};
use eva_voice::wire::SetupState;
use serde_json::{json, Value};

use super::*;
use machine::Cancel;

/// A real Eva on a free port, with nothing of this computer.
struct Eva {
    base: String,
    data: tempfile::TempDir,
    desk: Desk,
}

/// A port where nothing answers.
const NOWHERE: &str = "http://127.0.0.1:9";
const TOKEN: (&str, &str) = ("Authorization", "Bearer t0k");

impl Eva {
    async fn start(speech_url: &str, desk: Desk) -> Self {
        Self::start_in(tempfile::tempdir().unwrap(), speech_url, desk).await
    }

    async fn start_in(data: tempfile::TempDir, speech_url: &str, desk: Desk) -> Self {
        let mut state = crate::tests::state_with_token(data.path(), "t0k");
        let mut cfg = EvaConfig::default();
        cfg.recordings.speech_url = speech_url.into();
        state.cfg = Arc::new(cfg);
        state.db.voice = desk.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = crate::build_router(state).into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { base, data, desk }
    }

    async fn ask(&self, method: &str, path: &str, headers: &[(&str, &str)], body: impl Into<Vec<u8>>) -> (u16, Value) {
        let mut request = ureq::request(method, &format!("{}{path}", self.base)).set("Content-Type", "application/json");
        for (name, value) in headers {
            request = request.set(name, if *value == "own" { &self.base } else { value });
        }
        let body = body.into();
        let ask = move || match request.send_bytes(&body) {
            Ok(answer) | Err(ureq::Error::Status(_, answer)) => (answer.status(), answer.into_json().unwrap_or_default()),
            Err(e) => panic!("{e}"),
        };
        tokio::task::spawn_blocking(ask).await.unwrap()
    }

    async fn page(&self, method: &str, path: &str, body: impl Into<Vec<u8>>) -> (u16, Value) {
        self.ask(method, path, &[TOKEN, ("Origin", "own")], body).await
    }

    async fn status(&self) -> Status {
        serde_json::from_value(self.page("GET", "/api/voice", "").await.1).unwrap()
    }

    async fn begin(&self) -> String {
        let asked = json!({"languages": ["en-SE", "sv"], "hints": ["demo-repo"]}).to_string();
        let (status, take) = self.page("POST", "/api/voice/takes", asked).await;
        assert_eq!(status, 200, "{take}");
        format!("/api/voice/takes/{}", take["id"].as_str().unwrap())
    }

    /// Speak for so long, in pieces of 300 ms.
    async fn speak(&self, take: &str, from: usize, ms: usize) -> Value {
        let mut last = Value::Null;
        for (n, piece) in tone(ms).chunks(9_600).enumerate() {
            let (status, said) = self.page("POST", &format!("{take}/sound?from={}", from + n * 9_600), piece).await;
            assert_eq!(status, 200, "{said}");
            last = said;
        }
        last
    }

    /// Ask until it is so.
    async fn until(&self, what: impl Fn(&Status) -> bool) -> Status {
        for _ in 0..600 {
            let now = self.status().await;
            if what(&now) {
                return now;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("it never came: {:?}", self.status().await);
    }
}

async fn soon(what: impl Fn() -> bool) -> bool {
    for _ in 0..1000 {
        if what() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

fn tone(ms: usize) -> Vec<u8> {
    eva_voice::sound::bytes(&(0..ms * 16).map(|n| if n % 40 < 20 { 6000 } else { -6000 }).collect::<Vec<i16>>())
}

fn code(answer: &(u16, Value)) -> (u16, &str) {
    (answer.0, answer.1["code"].as_str().unwrap_or_default())
}

#[tokio::test]
async fn speech_is_for_signed_in_pages_of_this_eva() {
    let changes = [
        ("DELETE", "/api/voice"), ("PUT", "/api/voice/languages"), ("POST", "/api/voice/setup"), ("DELETE", "/api/voice/setup"), ("POST", "/api/voice/takes"),
        ("DELETE", "/api/voice/takes/x"), ("POST", "/api/voice/takes/x/sound?from=0"), ("POST", "/api/voice/takes/x/end"),
    ];
    let eva = Eva::start(NOWHERE, Desk::default()).await;
    assert_eq!(eva.ask("GET", "/api/voice", &[], "").await.0, 401);
    for (method, path) in changes {
        assert_eq!(eva.ask(method, path, &[], "").await.0, 401, "{method} {path}");
        assert_eq!(eva.ask(method, path, &[TOKEN, ("Origin", "https://example.com")], "").await.0, 403, "{method} {path}");
        let (status, _) = eva.page(method, path, "").await;
        assert!(status != 401 && status != 403, "{method} {path}: {status}");
    }
}

#[tokio::test]
async fn without_an_engine_eva_says_that_speech_is_not_set_up() {
    let eva = Eva::start(NOWHERE, Desk::default()).await;
    let status = eva.status().await;
    assert!(!status.ready && status.setup.is_none() && status.knows.is_empty() && !status.computer.is_empty(), "{status:?}");
    let asked = json!({"languages": ["en"]}).to_string();
    assert_eq!(code(&eva.page("POST", "/api/voice/takes", asked).await), (409, "not_ready"));
}

#[tokio::test]
async fn tiny_choice_is_for_one_take_and_never_uses_another_server_by_mistake() {
    let server = Server::start();
    let eva = Eva::start(&server.url(), Desk::default()).await;
    let asked = json!({"languages":["sv"]}).to_string();
    let route = "/api/voice/takes?engine=tiny";
    assert_eq!(code(&eva.page("POST", route, asked).await), (409, "not_ready"));
    let other = json!({"languages":["fr"]}).to_string();
    assert_eq!(code(&eva.page("POST", route, other).await), (400, "bad_languages"));
    assert_eq!(eva.status().await.words, Words::Live);
    let id = eva.begin().await;
    eva.page("DELETE", &id, "").await;
}

#[tokio::test]
async fn speech_becomes_words_while_it_comes_in_and_nothing_of_it_is_kept() {
    let server = Server::start();
    let eva = Eva::start(&server.url(), Desk::default()).await;
    let status = eva.status().await;
    assert!(status.ready && status.words == Words::Live && status.setup.is_none(), "{status:?}");
    let take = eva.begin().await;
    eva.speak(&take, 0, 1800).await;
    let mut live = Value::Null;
    for _ in 0..100 {
        // The same piece again asks for the words and adds nothing.
        live = eva.page("POST", &format!("{take}/sound?from=0"), &tone(300)[..]).await.1;
        if live["live"] != "" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!((live["next"].as_u64(), live["committed"].as_str()), (Some(57_600), Some("")));
    assert!(live["live"].as_str().unwrap().starts_with("one two"), "{live}");
    eva.speak(&take, 57_600, 600).await;
    let (status, said) = eva.page("POST", &format!("{take}/end"), "{}").await;
    assert_eq!((status, &said["text"], &said["language"], &said["sound_ms"]), (200, &json!("one two three four five six"), &json!("en"), &json!(2400)));
    let (_, again) = eva.page("POST", &format!("{take}/end"), "{}").await;
    assert_eq!(again["text"], said["text"], "an answer that got lost can be asked for again");
    assert_eq!(code(&eva.page("POST", &format!("{take}/sound?from=76800"), &tone(300)[..]).await), (404, "no_take"));
    assert!(server.asked().iter().all(|fields| fields.iter().any(|(name, value)| name == "file" && value == "sound.wav")));
    let mut files = vec![eva.data.path().to_path_buf()];
    while let Some(path) = files.pop() {
        if path.is_dir() {
            files.extend(std::fs::read_dir(path).unwrap().flatten().map(|entry| entry.path()));
        } else {
            let raw = std::fs::read(&path).unwrap();
            let has = |text: &str| raw.windows(text.len()).any(|part| part == text.as_bytes());
            assert!(!has("one two three") && !has("demo-repo"), "{}", path.display());
        }
    }
}

#[tokio::test]
async fn sound_that_does_not_fit_is_refused_with_a_reason() {
    let server = Server::start();
    let eva = Eva::start(&server.url(), Desk::default()).await;
    let take = eva.begin().await;
    eva.speak(&take, 0, 300).await;
    let gap = eva.page("POST", &format!("{take}/sound?from=20000"), &tone(300)[..]).await;
    assert_eq!((code(&gap), gap.1["next"].as_u64()), ((409, "gap"), Some(9_600)));
    for (from, body) in [("9600", vec![1; 3]), ("9601", vec![0; 2]), ("x", vec![0; 2]), ("9600", vec![0; wire::PIECE + 2])] {
        assert_eq!(code(&eva.page("POST", &format!("{take}/sound?from={from}"), body).await), (400, "bad_sound"));
    }
    assert_eq!(eva.page("DELETE", &take, "").await.0, 204);
    assert_eq!(eva.page("DELETE", &take, "").await.0, 204);
    assert_eq!(code(&eva.page("POST", &format!("{take}/end"), "{}").await), (404, "no_take"));
    for asked in [json!({}), json!({"languages": []}), json!({"languages": ["xx"]}), json!({"languages": ["en", "sv", "tr", "de", "fr", "es"]})] {
        assert_eq!(code(&eva.page("POST", "/api/voice/takes", asked.to_string()).await), (400, "bad_languages"), "{asked}");
    }
}

#[tokio::test]
async fn four_takes_at_once_and_a_forgotten_one_makes_room() {
    let server = Server::start();
    let eva = Eva::start(&server.url(), Desk::default()).await;
    let mut takes = Vec::new();
    for _ in 0..wire::TAKES_AT_ONCE {
        takes.push(eva.begin().await);
    }
    let asked = json!({"languages": ["en"]}).to_string();
    assert_eq!(code(&eva.page("POST", "/api/voice/takes", asked.clone()).await), (429, "busy"));
    assert_eq!(eva.page("POST", &format!("{}/end", takes[1]), "{}").await.0, 200);
    takes.push(eva.begin().await);
    assert_eq!(code(&eva.page("POST", "/api/voice/takes", asked).await), (429, "busy"), "one that is written down does not count");
    eva.desk.takes.wait(takes[0].rsplit('/').next().unwrap(), Duration::from_secs(wire::IDLE_SECONDS));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(code(&eva.page("POST", &format!("{}/end", takes[0]), "{}").await), (404, "no_take"));
    eva.begin().await;
}

#[tokio::test]
async fn the_end_does_not_wait_for_a_look_and_trouble_can_be_tried_again() {
    let server = Server::start();
    let eva = Eva::start(&server.url(), Desk::default()).await;
    let take = eva.begin().await;
    server.slow(Duration::from_secs(30));
    eva.speak(&take, 0, 1500).await;
    assert!(soon(|| !server.asked().is_empty()).await, "a look is on its way");
    // The last word comes after the server has the preview. It must be replaced.
    eva.speak(&take, 48_000, 300).await;
    server.away(true);
    let gone = tokio::time::timeout(Duration::from_secs(10), eva.page("POST", &format!("{take}/end"), "{}"))
        .await.expect("the end waited for the preview");
    assert_eq!((code(&gone), gone.1["error"].as_str()), ((502, "away"), Some("The speech engine does not answer.")));
    assert!(soon(|| server.left() == 1).await, "the server heard that nobody waits");
    server.away(false);
    server.slow(Duration::ZERO);
    let (status, said) = eva.page("POST", &format!("{take}/end"), "{}").await;
    assert_eq!((status, &said["text"], &said["sound_ms"]), (200, &json!("one two three four"), &json!(1800)));
}

#[tokio::test]
async fn the_languages_of_the_person_are_kept() {
    let eva = Eva::start(NOWHERE, Desk::default()).await;
    assert_eq!(eva.status().await.languages, Vec::<String>::new());
    let (status, chosen) = eva.page("PUT", "/api/voice/languages", json!({"languages": ["sv-SE", "en", "tr", "en-GB"]}).to_string()).await;
    assert_eq!((status, &chosen), (200, &json!({"languages": ["sv", "en", "tr"]})));
    assert_eq!(eva.status().await.languages, ["sv", "en", "tr"]);
    for bad in ["{}", r#"{"languages": []}"#, "not json"] {
        assert_eq!(code(&eva.page("PUT", "/api/voice/languages", bad).await), (400, "bad_languages"), "{bad}");
    }
    assert_eq!(eva.status().await.languages, ["sv", "en", "tr"]);
}

/// A computer where a press gets files that a test makes.
struct Shop {
    computer: Computer<'static>,
    /// Where its programs are, and what "Homebrew" puts there.
    bin: PathBuf,
    brew: bool,
    fetched: AtomicU64,
    /// A download that waits for its cancel, or fails.
    download: Download,
}

#[derive(Clone, Copy, PartialEq)]
enum Download {
    Works,
    Waits,
    Fails,
    /// The first program does not start here.
    FirstIsBroken,
}

impl Shop {
    fn new(bin: &Path, system: &'static str, download: Download) -> Self {
        let computer = Computer { system, chip: "x86_64", nvidia: system == "windows" };
        Self { computer, bin: bin.into(), brew: system == "macos", fetched: AtomicU64::new(0), download }
    }

    /// A Mac with a chip of Apple and with Eva's own program for English.
    #[cfg(unix)]
    fn mac(bin: &Path, brew: bool) -> Self {
        own::tests::program(bin, EARS);
        let shop = Self::new(bin, "macos", Download::Works);
        Self { computer: Computer { chip: "aarch64", ..shop.computer }, brew, ..shop }
    }
}

const EARS: &str = "eva-ears";

impl Machine for Arc<Shop> {
    fn computer(&self) -> Computer<'static> {
        self.computer
    }

    fn program(&self, name: &str) -> Option<PathBuf> {
        Some(self.bin.join(name)).filter(|path| path.is_file() || (name == "brew" && self.brew))
    }

    fn ears(&self) -> Option<PathBuf> {
        Some(self.bin.join(EARS)).filter(|path| path.is_file())
    }

    fn free(&self, _: &Path) -> Option<u64> {
        Some(u64::MAX)
    }

    fn brew(&self, _: &Path, _: &Cancel) -> bool {
        #[cfg(unix)]
        own::tests::program(&self.bin, "whisper-server");
        true
    }

    fn fetch(&self, file: &File, to: &Path, stop: &Cancel) -> Result<(), DownloadError> {
        self.fetched.fetch_add(1, Ordering::SeqCst);
        let write = |path: &Path, bytes| std::fs::File::create(path).unwrap().set_len(bytes).unwrap();
        if self.download == Download::Fails {
            return Err(DownloadError::HttpStatus { status: 500, name: file.name.into() });
        }
        if self.download == Download::Waits {
            write(&to.with_file_name(format!("{}.part", file.name)), 1_000);
            while !stop.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            return Err(DownloadError::Cancelled);
        }
        if file.name.ends_with(".bin") || file.name.ends_with(".gguf") {
            write(to, file.bytes);
            return Ok(());
        }
        #[cfg(unix)]
        {
            if file.name.starts_with("transcribe") {
                pack(to, &format!("transcribe-native/{LIBRARY}"), b"a library");
                return Ok(());
            }
            let folder = tempfile::tempdir().unwrap();
            let broken = self.fetched.load(Ordering::SeqCst) == 1 && self.download == Download::FirstIsBroken;
            let program = if broken { b"#!/bin/sh\nexit 1\n".to_vec() } else { std::fs::read(own::tests::program(folder.path(), "whisper-server")).unwrap() };
            pack(to, "Release/whisper-server", &program);
        }
        Ok(())
    }
}

/// One program in an archive, of the kind that the name says.
#[cfg(unix)]
fn pack(to: &Path, name: &str, program: &[u8]) {
    let archive = std::fs::File::create(to).unwrap();
    if to.extension().is_some_and(|end| end == "zip") {
        let mut zip = zip::ZipWriter::new(archive);
        zip.start_file(name, zip::write::SimpleFileOptions::default().unix_permissions(0o755)).unwrap();
        std::io::Write::write_all(&mut zip, program).unwrap();
        zip.finish().unwrap();
        return;
    }
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(archive, flate2::Compression::fast()));
    let mut head = tar::Header::new_gnu();
    head.set_size(program.len() as u64);
    head.set_mode(0o755);
    tar.append_data(&mut head, name, program).unwrap();
    tar.into_inner().unwrap().finish().unwrap();
}

fn shop(bin: &Path, system: &'static str, download: Download) -> Desk {
    Desk::with(Arc::new(Shop::new(bin, system, download)))
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn one_press_gets_a_program_and_a_model_and_then_eva_writes_speech_down() {
    let bin = tempfile::tempdir().unwrap();
    let eva = Eva::start(NOWHERE, shop(bin.path(), "linux", Download::Works)).await;
    let offer = eva.status().await;
    let setup = offer.setup.unwrap();
    assert_eq!((offer.ready, setup.state, setup.bytes, setup.done, setup.may), (false, SetupState::Offer, 584_454_903, 0, true));
    assert!(offer.knows.contains(&"sv".to_string()));
    let (status, started) = eva.page("POST", "/api/voice/setup", "{}").await;
    assert_eq!(status, 200, "{started}");
    let ready = eva.until(|now| now.ready).await;
    assert_eq!((ready.setup, ready.words), (None, Words::End), "a processor does not keep up with speech");
    let speech = eva.data.path().join("speech");
    assert!(speech.join("engine/whisper-server").is_file() && speech.join(TURBO.name).is_file() && !speech.join("new").exists());
    let take = eva.begin().await;
    eva.speak(&take, 0, 900).await;
    assert_eq!(eva.page("POST", &format!("{take}/end"), "{}").await.1["text"], "one two");
    let running = own::record(eva.data.path(), own::WHISPER);
    assert!(running.is_file(), "the server stays for the next words");
    eva.desk.end();
    assert!(!running.exists(), "and ends with Eva");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_mac_gets_the_program_from_homebrew() {
    let bin = tempfile::tempdir().unwrap();
    let eva = Eva::start(NOWHERE, shop(bin.path(), "macos", Download::Works)).await;
    assert_eq!(eva.status().await.setup.unwrap().bytes, TURBO.bytes);
    eva.page("POST", "/api/voice/setup", "{}").await;
    assert_eq!(eva.until(|now| now.ready).await.words, Words::Live);
    assert!(bin.path().join("whisper-server").is_file());
}

/// The bytes of the library for a Mac.
const LIBRARY_BYTES: u64 = 2_823_711;

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn english_alone_needs_nothing_but_its_own_engine() {
    let bin = tempfile::tempdir().unwrap();
    // Without Homebrew.
    let eva = Eva::start(NOWHERE, Desk::with(Arc::new(Shop::mac(bin.path(), false)))).await;
    let ask = |path: &'static str| eva.page("GET", path, "");
    let english = ask("/api/voice?for=en-US,en").await.1;
    assert_eq!((&english["setup"]["bytes"], &english["setup"]["better"]), (&json!(LIBRARY_BYTES + COHERE.bytes), &json!(false)));
    assert_eq!(english["knows"], json!(["en"]), "whisper cannot come here");
    assert_eq!(ask("/api/voice?for=sv").await.1["setup"], Value::Null);
    eva.page("POST", "/api/voice/setup?for=en", "{}").await;
    let ready = eva.until(|now| now.ready).await;
    assert_eq!((ready.setup, ready.words), (None, Words::Live));
    let speech = eva.data.path().join("speech");
    assert!(speech.join(COHERE.name).is_file() && !speech.join("new").exists() && !speech.join("engine").exists());
    assert_eq!(std::fs::read(speech.join("transcribe-native-0.6.0-macos-arm64-metal").join(LIBRARY)).unwrap(), b"a library");
    let asked = json!({"languages": ["en"]}).to_string();
    let take = format!("/api/voice/takes/{}", eva.page("POST", "/api/voice/takes", asked).await.1["id"].as_str().unwrap());
    eva.speak(&take, 0, 900).await;
    assert_eq!(eva.page("POST", &format!("{take}/end"), "{}").await.1["text"], "one two");
    let running = own::record(eva.data.path(), own::ENGLISH);
    assert!(running.is_file() && !own::record(eva.data.path(), own::WHISPER).exists());
    eva.desk.end();
    assert!(!running.exists());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn with_several_languages_whisper_comes_first_and_english_gets_better_after_it() {
    let bin = tempfile::tempdir().unwrap();
    let eva = Eva::start(NOWHERE, Desk::with(Arc::new(Shop::mac(bin.path(), true)))).await;
    let offer = eva.status().await.setup.unwrap();
    assert_eq!((offer.bytes, offer.better), (TURBO.bytes + LIBRARY_BYTES + COHERE.bytes, false));
    eva.page("POST", "/api/voice/setup", "{}").await;
    assert_eq!(eva.until(|now| now.ready && now.setup.is_none()).await.words, Words::Live);
    let take = eva.begin().await;
    eva.speak(&take, 0, 900).await;
    assert_eq!(eva.page("POST", &format!("{take}/end"), "{}").await.1["text"], "one two");
    let data = eva.data.path();
    assert!(own::record(data, own::WHISPER).is_file() && own::record(data, own::ENGLISH).is_file());
    assert!(std::fs::read_to_string(bin.path().join("asked")).unwrap().contains("--library"));
    eva.desk.end();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn somebody_with_whisper_is_offered_the_better_engine_and_speaks_on_when_it_does_not_start() {
    let bin = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(data.path().join("speech")).unwrap();
    std::fs::File::create(data.path().join("speech").join(TURBO.name)).unwrap().set_len(TURBO.bytes).unwrap();
    let shop = Shop::mac(bin.path(), true);
    own::tests::program(bin.path(), "whisper-server");
    std::fs::write(bin.path().join(EARS), "#!/bin/sh\nexit 1\n").unwrap();
    let eva = Eva::start_in(data, NOWHERE, Desk::with(Arc::new(shop))).await;
    let now = eva.status().await;
    let better = now.setup.unwrap();
    assert_eq!((now.ready, better.state, better.better, better.bytes, better.why.as_str()), (true, SetupState::Offer, true, LIBRARY_BYTES + COHERE.bytes, ""));
    assert_eq!(eva.page("GET", "/api/voice?for=sv,tr", "").await.1["setup"], Value::Null, "nobody speaks English");
    eva.page("POST", "/api/voice/setup", "{}").await;
    let failed = eva.until(|now| now.setup.as_ref().unwrap().state == SetupState::Failed).await;
    let setup = failed.setup.unwrap();
    assert_eq!((failed.ready, setup.better, setup.why.as_str()), (true, true, "The speech engine does not start on this computer."));
    let take = eva.begin().await;
    eva.speak(&take, 0, 900).await;
    assert_eq!(eva.page("POST", &format!("{take}/end"), "{}").await.1["text"], "one two");
    eva.desk.end();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn when_the_engine_for_english_does_not_start_the_next_press_gets_whisper() {
    let bin = tempfile::tempdir().unwrap();
    let shop = Shop::mac(bin.path(), true);
    std::fs::write(bin.path().join(EARS), "#!/bin/sh\nexit 1\n").unwrap();
    let eva = Eva::start(NOWHERE, Desk::with(Arc::new(shop))).await;
    eva.page("PUT", "/api/voice/languages", r#"{"languages": ["en"]}"#).await;
    assert_eq!(eva.status().await.setup.unwrap().bytes, LIBRARY_BYTES + COHERE.bytes);
    eva.page("POST", "/api/voice/setup", "{}").await;
    let failed = eva.until(|now| now.setup.as_ref().unwrap().state == SetupState::Failed).await;
    assert_eq!((failed.ready, failed.setup.unwrap().bytes), (false, TURBO.bytes));
    eva.page("POST", "/api/voice/setup", "{}").await;
    eva.until(|now| now.ready).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_engine_for_english_that_starts_no_more_gives_way_to_whisper() {
    for homebrew in [true, false] {
        let bin = tempfile::tempdir().unwrap();
        let eva = Eva::start(NOWHERE, Desk::with(Arc::new(Shop::mac(bin.path(), homebrew)))).await;
        eva.page("PUT", "/api/voice/languages", r#"{"languages": ["en"]}"#).await;
        eva.page("POST", "/api/voice/setup", "{}").await;
        eva.until(|now| now.ready).await;
        // An update of the system, for example.
        std::fs::write(bin.path().join(EARS), "#!/bin/sh\nexit 1\n").unwrap();
        let asked = json!({"languages": ["en"]}).to_string();
        let begin = || eva.page("POST", "/api/voice/takes", asked.clone());
        let take = format!("/api/voice/takes/{}", begin().await.1["id"].as_str().unwrap());
        eva.speak(&take, 0, 900).await;
        assert_eq!(code(&eva.page("POST", &format!("{take}/end"), "{}").await), (502, "away"));
        let now = eva.status().await;
        if !homebrew {
            assert!(now.ready && now.setup.is_none(), "nothing else can come, so the next press tries it again");
            continue;
        }
        assert_eq!((now.ready, now.setup.unwrap().bytes), (false, TURBO.bytes));
        assert_eq!(code(&begin().await), (409, "not_ready"));
        eva.page("POST", "/api/voice/setup", "{}").await;
        eva.until(|now| now.ready).await;
        let take = format!("/api/voice/takes/{}", begin().await.1["id"].as_str().unwrap());
        eva.speak(&take, 0, 900).await;
        assert_eq!(eva.page("POST", &format!("{take}/end"), "{}").await.1["text"], "one two");
        eva.desk.end();
    }
}

#[tokio::test]
async fn a_name_is_written_as_the_person_writes_it() {
    let server = Server::start();
    server.says("Look at Demo Repo.");
    let eva = Eva::start(&server.url(), Desk::default()).await;
    let take = eva.begin().await;
    eva.speak(&take, 0, 900).await;
    assert_eq!(eva.page("POST", &format!("{take}/end"), "{}").await.1["text"], "Look at demo-repo.");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn when_the_program_for_the_graphics_card_does_not_start_the_other_one_is_fetched() {
    let bin = tempfile::tempdir().unwrap();
    let shop = Arc::new(Shop::new(bin.path(), "windows", Download::FirstIsBroken));
    let eva = Eva::start(NOWHERE, Desk::with(shop.clone())).await;
    eva.page("POST", "/api/voice/setup", "{}").await;
    eva.until(|now| now.ready).await;
    assert_eq!(shop.fetched.load(Ordering::SeqCst), 4, "two programs, and the model is looked at twice");
}

#[tokio::test]
async fn a_setup_can_be_stopped_and_tells_why_it_failed() {
    let bin = tempfile::tempdir().unwrap();
    let eva = Eva::start(NOWHERE, shop(bin.path(), "linux", Download::Waits)).await;
    // The first look at a computer can take longer than a page waits for it.
    eva.until(|now| now.setup.is_some()).await;
    let started = eva.page("POST", "/api/voice/setup", "{}").await.1;
    assert_eq!(started["setup"]["state"], "running");
    let asked = json!({"languages": ["en"]}).to_string();
    assert_eq!(code(&eva.page("POST", "/api/voice/takes", asked).await), (409, "setup_running"));
    eva.until(|now| now.setup.as_ref().is_some_and(|setup| setup.done == 1_000)).await;
    eva.page("DELETE", "/api/voice/setup", "").await;
    let stopped = eva.until(|now| now.setup.as_ref().is_some_and(|setup| setup.state != SetupState::Running)).await.setup.unwrap();
    assert_eq!((stopped.state, stopped.done, stopped.why.as_str()), (SetupState::Offer, 1_000, "The speech server at 127.0.0.1:9 does not answer."), "it goes on from there");

    let eva = Eva::start(NOWHERE, shop(bin.path(), "linux", Download::Fails)).await;
    eva.until(|now| now.setup.is_some()).await;
    eva.page("POST", "/api/voice/setup", "{}").await;
    let failed = eva.until(|now| now.setup.as_ref().is_some_and(|setup| setup.state != SetupState::Running)).await.setup.unwrap();
    assert_eq!((failed.state, failed.why.as_str()), (SetupState::Failed, "The download stopped. Check the connection and try again."));
}

#[tokio::test]
async fn a_server_that_starts_late_is_found_at_the_next_press_and_one_that_is_away_is_named() {
    let bin = tempfile::tempdir().unwrap();
    let server = Server::start();
    server.away(true);
    let eva = Eva::start(&server.url(), shop(bin.path(), "linux", Download::Fails)).await;
    let host = server.url().trim_start_matches("http://").trim_end_matches('/').to_string();
    assert_eq!(eva.status().await.setup.unwrap().why, format!("The speech server at {host} does not answer."));
    server.away(false);
    eva.begin().await;
    assert!(eva.status().await.ready, "the page hears of it too");
}

#[test]
fn a_server_of_the_person_is_named_without_its_password() {
    assert_eq!(away("http://me:secret@gpu-box:4330/x"), "The speech server at gpu-box:4330 does not answer.");
    assert_eq!((away(""), away(&crate::speech::SpeechConfig::default().speech_url)), (String::new(), String::new()));
}

#[tokio::test]
async fn a_phone_cannot_install_a_program() {
    let bin = tempfile::tempdir().unwrap();
    let eva = Eva::start(NOWHERE, shop(bin.path(), "linux", Download::Fails)).await;
    eva.until(|now| now.setup.is_some()).await;
    let phone = [TOKEN, ("Origin", "own"), ("User-Agent", "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X)")];
    let (_, status) = eva.ask("GET", "/api/voice", &phone, "").await;
    assert_eq!((&status["setup"]["state"], &status["setup"]["may"]), (&json!("offer"), &json!(false)));
    let refused = eva.ask("POST", "/api/voice/setup", &phone, "{}").await;
    assert_eq!(code(&refused), (403, "not_here"));
    assert_eq!(refused.1["error"], format!("Open Eva on {} to set this up.", computer_name()));
    let proxy = [TOKEN, ("X-Forwarded-For", "192.0.2.10")];
    assert_eq!(code(&eva.ask("POST", "/api/voice/setup", &proxy, "{}").await), (403, "not_here"));
}

#[test]
fn what_is_here_decides_what_is_offered() {
    let data = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let speech = here::folder(data.path());
    std::fs::create_dir_all(speech.join("engine")).unwrap();
    let put = |path: PathBuf, bytes| std::fs::File::create(path).unwrap().set_len(bytes).unwrap();
    let look = |system, languages: &[&str]| {
        let languages: Vec<String> = languages.iter().map(|code| code.to_string()).collect();
        Here::look(&Arc::new(Shop::new(bin.path(), system, Download::Fails)), data.path(), NOWHERE, &languages, false)
    };
    let bytes = |here: &Here| here.missing.as_ref().map(|missing| missing.files().iter().map(|file| file.bytes).sum::<u64>());

    // The model of the videos and whisper-cli are enough for words at the end, and a press gets more.
    put(speech.join("ggml-base.bin"), 5);
    put(bin.path().join("whisper-cli"), 5);
    let base = look("linux", &[]);
    assert!(base.ready() && !base.live() && base.own.is_none(), "{base:?}");
    assert_eq!(bytes(&base), Some(584_454_903));
    assert_eq!(bytes(&look("macos", &[])), Some(TURBO.bytes), "Homebrew left out the server, so only the model is missing");

    // English alone on a processor takes the small model, and Swedish asks for the large one.
    put(speech.join(format!("engine/whisper-server{}", std::env::consts::EXE_SUFFIX)), 5);
    put(speech.join(SMALL.name), SMALL.bytes);
    let english = look("linux", &["en"]);
    assert_eq!((english.ready(), english.live(), bytes(&english)), (true, false, None));
    let both = look("linux", &["en", "sv"]);
    assert_eq!((both.ready(), bytes(&both)), (true, Some(TURBO.bytes)));

    // A file that was cut off is no model.
    put(speech.join(TURBO.name), TURBO.bytes - 1);
    assert_eq!(bytes(&look("linux", &["en", "sv"])), Some(TURBO.bytes));
    put(speech.join(TURBO.name), TURBO.bytes);
    put(speech.join("engine/ggml-cuda.dll"), 5);
    let whole = look("windows", &["en", "sv"]);
    assert_eq!((whole.live(), bytes(&whole)), (true, None));
    assert!(whole.own.unwrap().0.model.ends_with(TURBO.name));

    // The health check looks for the same files.
    assert_eq!(eva_doctor::SPEECH_MODELS[..2], [TURBO.name, SMALL.name]);
    let mac = Computer { system: "macos", chip: "aarch64", nvidia: false }.english().unwrap();
    assert_eq!(eva_doctor::SPEECH_ENGLISH, [mac.folder(), mac.model.name]);

    // Without Homebrew and without a file for it there is nothing to offer.
    let nothing = Here::look(&machine::Bare, &data.path().join("other"), NOWHERE, &[], false);
    assert!(!nothing.ready() && nothing.missing.is_none());
}

#[test]
fn a_test_never_has_the_programs_of_this_computer() {
    assert!(Desk::default().machine.program("brew").is_none());
    let real = machine::ThisComputer;
    assert_eq!(real.computer().system, std::env::consts::OS);
    assert!(real.free(&std::env::temp_dir()).is_some_and(|free| free > 0) && real.program("no-such-program").is_none());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn delete_voice_stops_running_speech_helpers_and_needs_a_person_here() {
    let bin = tempfile::tempdir().unwrap();
    let eva = Eva::start(NOWHERE, Desk::with(Arc::new(Shop::mac(bin.path(), false)))).await;
    eva.page("POST", "/api/voice/setup?for=en", "{}").await;
    assert!(eva.until(|now| now.ready).await.ready);
    let asked = json!({"languages": ["en"]}).to_string();
    let take = format!("/api/voice/takes/{}", eva.page("POST", "/api/voice/takes", asked).await.1["id"].as_str().unwrap());
    eva.speak(&take, 0, 900).await;
    assert_eq!(eva.page("POST", &format!("{take}/end"), "{}").await.1["text"], "one two");
    let running = own::record(eva.data.path(), own::ENGLISH);
    assert!(running.is_file(), "eva-ears helper should be running");

    // Refused through a proxy.
    let proxy = [TOKEN, ("X-Forwarded-For", "192.0.2.10")];
    assert_eq!(code(&eva.ask("DELETE", "/api/voice", &proxy, "").await), (403, "not_here"));
    assert!(running.is_file());

    // Allowed locally: stops helper and removes its record.
    let (status, _) = eva.page("DELETE", "/api/voice", "").await;
    assert_eq!(status, 204);
    assert!(!running.exists(), "speech helper record should be removed");
}

#[test]
fn three_languages_offer_verified_packs_without_a_program() {
    let root = tempfile::tempdir().unwrap();
    let look = |ls: &[&str]| Here::look(&machine::Bare, root.path(), NOWHERE,
        &ls.iter().map(|s| s.to_string()).collect::<Vec<_>>(), false);
    let all = ["tr", "en", "sv"];
    let missing = look(&all).missing.unwrap();
    assert_eq!(missing.files(), eva_voice::tiny::PACKS);
    assert!(!missing.needs_whisper());
    let folder = here::folder(root.path());
    std::fs::create_dir(&folder).unwrap();
    for file in missing.files() {
        std::fs::File::create(folder.join(file.name)).unwrap().set_len(file.bytes).unwrap();
    }
    assert!(look(&all).ready());
    assert!(look(&["sv"]).tiny);
    assert!(!look(&["fi", "sv"]).tiny);
    assert!(!look(&[]).tiny);
}
