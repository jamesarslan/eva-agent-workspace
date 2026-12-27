//! `Eva.app` for the Mac and the disk image in which people get it.
use std::fs;
use std::path::{Path, PathBuf};

use crate::notices::{generate_notices, NOTICES_FILENAME};
use crate::runner::{shipped_bins_for_os, CommandRunner, CommandSpec, RealRunner, MAC_EXTRA_BINS};
use crate::scan::{scan_binary_entries, scan_text_entries, HostPrivacyInfo};

/// The program that draws the window. It is no `Eva`, because a Mac cannot tell that from `eva`.
const MAIN: &str = "eva-app";
const OLDEST_MACOS: &str = "13.0";
/// The one thing that the app may do beyond the hardened runtime. Without it macOS gives a page
/// in the app no sound and says nothing about it.
const MICROPHONE: &str = "com.apple.security.device.audio-input";
/// The one thing that `eva-ears` may do beyond it: load the library of transcribe.cpp, which other
/// people signed. That is why it is a program of its own. No other program of Eva may load foreign code.
const FOREIGN_LIBRARY: &str = "com.apple.security.cs.disable-library-validation";

/// What this program may do beyond the hardened runtime.
fn exception(name: &str) -> Option<&'static str> {
    match name {
        MAIN => Some(MICROPHONE),
        _ if MAC_EXTRA_BINS.contains(&name) => Some(FOREIGN_LIBRARY),
        _ => None,
    }
}

fn programs() -> impl Iterator<Item = &'static str> {
    shipped_bins_for_os("macos").into_iter().chain([MAIN])
}

/// The released app, or a copy that somebody tries beside it with a data folder of its own.
enum Kind {
    Release,
    Trial { data: PathBuf },
}

impl Kind {
    fn id(&self) -> &'static str {
        match self {
            Self::Release => "dev.eva.app",
            Self::Trial { .. } => "dev.eva.apptest",
        }
    }
}

/// Who signs, read from the environment. Without it the signature is only a seal of the files:
/// macOS then says that it does not know the maker.
#[derive(Default)]
struct Signing {
    identity: Option<String>,
    notary: Option<[String; 3]>,
}

impl Signing {
    fn from_env() -> Result<Self, String> {
        let read = |name: &str| std::env::var(name).ok().map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
        let notary = [read("EVA_MAC_NOTARY_KEY"), read("EVA_MAC_NOTARY_KEY_ID"), read("EVA_MAC_NOTARY_ISSUER")];
        Self::new(read("EVA_MAC_SIGN_IDENTITY"), notary)
    }

    fn new(identity: Option<String>, notary: [Option<String>; 3]) -> Result<Self, String> {
        if identity.as_ref().is_some_and(|name| !name.starts_with("Developer ID Application: ")) {
            return Err("EVA_MAC_SIGN_IDENTITY has to name a \"Developer ID Application\" certificate. Others work only on the computers of their owner.".into());
        }
        let given = notary.iter().flatten().count();
        if given != 0 && (given != 3 || identity.is_none()) {
            return Err("For Apple's check set EVA_MAC_SIGN_IDENTITY, EVA_MAC_NOTARY_KEY (the path of the .p8 file), EVA_MAC_NOTARY_KEY_ID and EVA_MAC_NOTARY_ISSUER together.".into());
        }
        let [Some(key), Some(id), Some(issuer)] = notary else { return Ok(Self { identity, notary: None }) };
        Ok(Self { identity, notary: Some([key, id, issuer]) })
    }
}

/// Build `Eva-<version>-macos-<arch>.dmg` in `out` from the programs in `bins`, and check it.
pub fn build_mac_app(root: &Path, bins: &Path, version: &str, out: &Path) -> Result<PathBuf, String> {
    let image = build(root, bins, version, out, &Kind::Release, &Signing::from_env()?, &RealRunner)?;
    check_mac_app(&image, version)?;
    Ok(image)
}

/// `xtask mac-app <programs> <out> [--try <data folder>]`
pub fn command(root: &Path, args: &[String]) -> Result<PathBuf, String> {
    let version = crate::read_eva_version(root)?;
    match args {
        [bins, out] => build_mac_app(root, Path::new(bins), &version, Path::new(out)),
        [bins, out, flag, data] if flag == "--try" && Path::new(data).is_absolute() => {
            build(root, Path::new(bins), &version, Path::new(out), &Kind::Trial { data: data.into() }, &Signing::default(), &RealRunner)
        }
        _ => Err("Usage: cargo run -p xtask -- mac-app <folder with the programs> <output folder> [--try <full path of a data folder>].".into()),
    }
}

/// The signature holds, the programs inside belong together, and nothing in the image tells
/// where it was built.
pub fn check_mac_app(image: &Path, version: &str) -> Result<(), String> {
    check(image, version, &HostPrivacyInfo::collect(&RealRunner, Path::new("/")), &RealRunner)
}

fn build(root: &Path, bins: &Path, version: &str, out: &Path, kind: &Kind, signing: &Signing, runner: &dyn CommandRunner) -> Result<PathBuf, String> {
    let image = out.join(format!("Eva-{version}-macos-{}.dmg", std::env::consts::ARCH));
    let stage = out.join("mac-app");
    let app = stage.join("Eva.app");
    let (inside, resources) = (app.join("Contents/MacOS"), app.join("Contents/Resources"));
    if stage.exists() {
        fs::remove_dir_all(&stage).map_err(|e| said(&stage, e))?;
    }
    for dir in [&inside, &resources] {
        fs::create_dir_all(dir).map_err(|e| said(dir, e))?;
    }
    for name in programs() {
        copy(&bins.join(name), &inside.join(name))?;
    }
    for name in ["Eva.icns", "Assets.car"] {
        copy(&root.join("brand/mac").join(name), &resources.join(name))?;
    }
    let write = |path: PathBuf, text: &str| fs::write(&path, text).map_err(|e| said(&path, e));
    if let Some((name, text)) = crate::find_licence_file(root)? {
        write(resources.join(name), &text)?;
    }
    if matches!(kind, Kind::Release) {
        write(resources.join(NOTICES_FILENAME), &generate_notices(runner, root)?)?;
    }
    write(app.join("Contents/Info.plist"), &info_plist(version, kind))?;

    // From the inside out, because the outer signature seals the inner ones.
    // Beside the stage, because everything in it is in the image.
    let entitlements = out.join("mac-app.entitlements");
    let signed = programs().try_for_each(|name| {
        let (what, id) = if name == MAIN { (app.clone(), None) } else { (inside.join(name), Some(format!("dev.eva.{name}"))) };
        let mut more: Vec<&str> = id.iter().flat_map(|id| ["--identifier", id.as_str()]).collect();
        if let Some(may) = exception(name) {
            write(entitlements.clone(), &plist(&format!("  <key>{may}</key>\n  <true/>\n")))?;
            more.extend(["--entitlements", text(&entitlements)?]);
        }
        sign(runner, signing, &what, &more)
    });
    let _ = fs::remove_file(&entitlements);
    signed?;
    if signing.notary.is_some() {
        let zip = out.join("mac-app.zip");
        run(runner, "/usr/bin/ditto", &["-c", "-k", "--keepParent", text(&app)?, text(&zip)?])?;
        notarize(runner, signing, &zip, &app)?;
        let _ = fs::remove_file(&zip);
    }

    #[cfg(unix)]
    std::os::unix::fs::symlink("/Applications", stage.join("Applications")).map_err(|e| said(&stage, e))?;
    run(runner, "/usr/bin/hdiutil", &["create", "-quiet", "-ov", "-volname", "Eva", "-fs", "HFS+", "-format", "UDZO", "-srcfolder", text(&stage)?, text(&image)?])?;
    if signing.identity.is_some() {
        sign(runner, signing, &image, &[])?;
        notarize(runner, signing, &image, &image)?;
    }
    fs::remove_dir_all(&stage).map_err(|e| said(&stage, e))?;
    Ok(image)
}

fn said(path: &Path, error: std::io::Error) -> String {
    format!("{}: {error}", path.display())
}

fn text(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| "The folder name is no plain text.".into())
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    fs::copy(from, to).map(|_| ()).map_err(|e| said(from, e))
}

fn run(runner: &dyn CommandRunner, program: &str, args: &[&str]) -> Result<String, String> {
    let spec = CommandSpec { program: program.into(), args: args.iter().map(ToString::to_string).collect(), cwd: ".".into(), env: vec![] };
    let output = runner.run(&spec)?;
    // The arguments may name a key, so the message has only the first one.
    output.success().then_some(output.stdout).ok_or_else(|| format!("{program} {} failed: {}", args.first().unwrap_or(&""), output.stderr.trim()))
}

/// The hardened runtime. `more` may name the one exception of a program, see [`exception`].
fn sign(runner: &dyn CommandRunner, signing: &Signing, what: &Path, more: &[&str]) -> Result<(), String> {
    let mut args = vec!["--force", "--options", "runtime"];
    match &signing.identity {
        Some(identity) => args.extend(["--timestamp", "--sign", identity]),
        None => args.extend(["--timestamp=none", "--sign", "-"]),
    }
    args.extend(more);
    args.push(text(what)?);
    run(runner, "/usr/bin/codesign", &args).map(|_| ())
}

/// Let Apple check `sent` and put the answer into `into`, so that it opens without a network.
fn notarize(runner: &dyn CommandRunner, signing: &Signing, sent: &Path, into: &Path) -> Result<(), String> {
    let Some([key, id, issuer]) = &signing.notary else { return Ok(()) };
    run(runner, "/usr/bin/xcrun", &["notarytool", "submit", text(sent)?, "--key", key, "--key-id", id, "--issuer", issuer, "--wait"])?;
    run(runner, "/usr/bin/xcrun", &["stapler", "staple", text(into)?]).map(|_| ())
}

fn info_plist(version: &str, kind: &Kind) -> String {
    let texts = [
        ("CFBundleDevelopmentRegion", "en"),
        ("CFBundleDisplayName", "Eva"),
        ("CFBundleExecutable", MAIN),
        ("CFBundleIconFile", "Eva"),
        ("CFBundleIconName", "Eva"),
        ("CFBundleIdentifier", kind.id()),
        ("CFBundleInfoDictionaryVersion", "6.0"),
        ("CFBundleName", "Eva"),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleShortVersionString", version),
        ("CFBundleVersion", version),
        ("LSApplicationCategoryType", "public.app-category.productivity"),
        ("LSMinimumSystemVersion", OLDEST_MACOS),
        ("NSPrincipalClass", "NSApplication"),
        ("NSDesktopFolderUsageDescription", "Eva reads and changes files on your desktop only for the work that you give her."),
        ("NSDocumentsFolderUsageDescription", "Eva reads and changes your documents only for the work that you give her."),
        ("NSDownloadsFolderUsageDescription", "Eva reads and changes your downloads only for the work that you give her."),
        ("NSRemovableVolumesUsageDescription", "Eva reads and changes files on this drive only for the work that you give her."),
        ("NSNetworkVolumesUsageDescription", "Eva reads and changes files on this network drive only for the work that you give her."),
        ("NSLocalNetworkUsageDescription", "Eva reaches models and computers in your network that you add in Settings."),
        ("NSMicrophoneUsageDescription", "Eva listens while you speak a message, and only after you press the microphone."),
        ("NSSpeechRecognitionUsageDescription", "Eva writes down what you say. It happens on this computer."),
    ];
    let line = |key: &str, value: &str| format!("  <key>{key}</key>\n  <string>{}</string>\n", escape(value));
    let mut body: String = texts.iter().map(|(key, value)| line(key, value)).collect();
    body.push_str("  <key>LSMultipleInstancesProhibited</key>\n  <true/>\n  <key>NSHighResolutionCapable</key>\n  <true/>\n");
    body.push_str("  <key>NSAppTransportSecurity</key>\n  <dict>\n    <key>NSAllowsLocalNetworking</key>\n    <true/>\n  </dict>\n");
    if let Kind::Trial { data } = kind {
        body.push_str(&format!("  <key>LSEnvironment</key>\n  <dict>\n  {}  </dict>\n", line("EVA_HOME", &data.to_string_lossy())));
    }
    plist(&body)
}

fn plist(body: &str) -> String {
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n{body}</dict>\n</plist>\n")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn check(image: &Path, version: &str, host: &HostPrivacyInfo, runner: &dyn CommandRunner) -> Result<(), String> {
    let place = image.with_extension("check");
    fs::create_dir_all(&place).map_err(|e| said(&place, e))?;
    run(runner, "/usr/bin/hdiutil", &["attach", "-quiet", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", text(&place)?, text(image)?])?;
    let checked = check_app(&place.join("Eva.app"), version, host, runner);
    let gone = run(runner, "/usr/bin/hdiutil", &["detach", "-quiet", text(&place)?]);
    let _ = fs::remove_dir(&place);
    checked.and(gone.map(|_| ()))
}

fn check_app(app: &Path, version: &str, host: &HostPrivacyInfo, runner: &dyn CommandRunner) -> Result<(), String> {
    run(runner, "/usr/bin/codesign", &["--verify", "--deep", "--strict", text(app)?])?;
    for name in programs() {
        let program = app.join("Contents/MacOS").join(name);
        let answer = run(runner, text(&program)?, &["--version"])?;
        // The workbench counts its versions on its own.
        if name != "wb" && answer.split_whitespace().nth(1) != Some(version) {
            return Err(format!("{name} inside the app says \"{}\", but the app is {version}.", answer.trim()));
        }
        let bytes = fs::read(&program).map_err(|e| said(&program, e))?;
        scan_binary_entries([(name, bytes.as_slice())], host)?;
        let may = run(runner, "/usr/bin/codesign", &["--display", "--entitlements", "-", "--xml", text(&program)?])?;
        let wanted = exception(name);
        if may.matches("<key>").count() != usize::from(wanted.is_some()) || wanted.is_some_and(|key| !may.contains(&format!("<key>{key}</key>"))) {
            return Err(format!("{name} may do other things than it should: only the app itself gets the microphone, only eva-ears loads a library of others, and nothing more."));
        }
    }
    let plist = app.join("Contents/Info.plist");
    let plist = fs::read_to_string(&plist).map_err(|e| said(&plist, e))?;
    if !plist.contains(&format!("<string>{version}</string>")) {
        return Err(format!("The app does not say that it is {version}."));
    }
    scan_text_entries([("Info.plist", plist.as_str())], host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::CommandOutput;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        ran: RefCell<Vec<String>>,
        version: &'static str,
        /// What each program may do.
        may: Vec<(&'static str, &'static str)>,
    }

    const RIGHT: [(&str, &str); 2] = [(MAIN, MICROPHONE), ("eva-ears", FOREIGN_LIBRARY)];

    impl CommandRunner for Fake {
        fn run(&self, spec: &CommandSpec) -> Result<CommandOutput, String> {
            let name = Path::new(&spec.program).file_name().unwrap().to_string_lossy().into_owned();
            self.ran.borrow_mut().push(format!("{name} {}", spec.args.join(" ")));
            let of = |program: &str| spec.args.last().is_some_and(|what| what.ends_with(&format!("/{program}")));
            let stdout = match spec.args.iter().any(|arg| arg == "--display") {
                true => self.may.iter().filter(|(program, _)| of(program)).map(|(_, key)| format!("<key>{key}</key><true/>")).collect(),
                false => format!("{name} {}\n", self.version),
            };
            Ok(CommandOutput { status_code: 0, stdout, stderr: String::new() })
        }
    }

    fn folders(dir: &Path) -> (PathBuf, PathBuf) {
        let (root, bins) = (dir.join("root"), dir.join("bins"));
        fs::create_dir_all(root.join("brand/mac")).unwrap();
        fs::create_dir_all(&bins).unwrap();
        for name in ["Eva.icns", "Assets.car"] {
            fs::write(root.join("brand/mac").join(name), name).unwrap();
        }
        for name in programs() {
            fs::write(bins.join(name), "program").unwrap();
        }
        (root, bins)
    }

    fn trial() -> Kind {
        Kind::Trial { data: "/home/user/a & b".into() }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_named_from_where_the_command_runs_is_found() {
        assert!(run(&RealRunner, "ls", &["Cargo.toml"]).unwrap().contains("Cargo.toml"));
    }

    #[cfg(unix)]
    #[test]
    fn the_programs_are_signed_before_the_app_around_them() {
        let dir = tempfile::tempdir().unwrap();
        let (root, bins) = folders(dir.path());
        let runner = Fake::default();
        let image = build(&root, &bins, "1.2.3", dir.path(), &trial(), &Signing::default(), &runner).unwrap();
        assert_eq!(image.file_name().unwrap().to_string_lossy(), format!("Eva-1.2.3-macos-{}.dmg", std::env::consts::ARCH));
        let ran = runner.ran.borrow();
        let signed: Vec<_> = ran.iter().filter(|ran| ran.starts_with("codesign")).collect();
        assert_eq!(signed.len(), 6);
        assert!(signed.iter().all(|ran| ran.contains("--options runtime") && ran.contains("--sign - ")), "{signed:?}");
        assert!(signed[5].ends_with("Eva.app") && signed[1].contains("--identifier dev.eva.eva-d"));
        let entitled: Vec<_> = signed.iter().map(|ran| ran.contains("--entitlements")).collect();
        assert_eq!(entitled, [false, false, false, false, true, true], "only the app and eva-ears have an exception");
        assert!(signed[4].contains("--identifier dev.eva.eva-ears") && signed[4].ends_with("MacOS/eva-ears"));
        assert!(!dir.path().join("mac-app.entitlements").exists());
        assert!(ran.last().unwrap().starts_with("hdiutil create"));
        assert!(ran.iter().all(|ran| !ran.contains("notarytool")));
    }

    #[test]
    fn a_maker_that_apple_knows_signs_and_sends_both() {
        let dir = tempfile::tempdir().unwrap();
        let (root, bins) = folders(dir.path());
        let some = |text: &str| Some(text.to_owned());
        let signing = Signing::new(some("Developer ID Application: Example (ABCDE12345)"), [some("/keys/k.p8"), some("K1"), some("I1")]).unwrap();
        let runner = Fake::default();
        build(&root, &bins, "1.2.3", dir.path(), &trial(), &signing, &runner).unwrap();
        let ran = runner.ran.borrow();
        let steps: Vec<_> = ran.iter().map(|ran| ran.split(' ').take(2).collect::<Vec<_>>().join(" ")).collect();
        assert_eq!(steps[6..], ["ditto -c", "xcrun notarytool", "xcrun stapler", "hdiutil create", "codesign --force", "xcrun notarytool", "xcrun stapler"]);
        assert!(Signing::new(some("Apple Development: Example"), [None, None, None]).is_err());
        assert!(Signing::new(None, [some("/keys/k.p8"), some("K1"), some("I1")]).is_err());
        assert!(Signing::new(some("Developer ID Application: Example"), [some("/keys/k.p8"), None, None]).is_err());
    }

    #[test]
    fn only_a_copy_to_try_carries_a_data_folder() {
        let (release, copy) = (info_plist("1.2.3", &Kind::Release), info_plist("1.2.3", &trial()));
        assert!(release.contains("<string>dev.eva.app</string>") && !release.contains("LSEnvironment"));
        for key in ["NSMicrophoneUsageDescription", "NSSpeechRecognitionUsageDescription"] {
            assert!(release.contains(key), "macOS ends an app that listens without {key}");
        }
        assert!(copy.contains("<string>dev.eva.apptest</string>") && copy.contains("<string>/home/user/a &amp; b</string>"));
    }

    #[cfg(unix)]
    #[test]
    fn the_check_finds_mixed_versions_and_private_paths() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Eva.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        for name in programs() {
            fs::write(app.join("Contents/MacOS").join(name), "built in /home/someone/src").unwrap();
        }
        fs::write(app.join("Contents/Info.plist"), info_plist("1.2.3", &Kind::Release)).unwrap();
        let runner = Fake { version: "1.2.3", may: RIGHT.to_vec(), ..Fake::default() };
        let mut host = HostPrivacyInfo::default();
        check_app(&app, "1.2.3", &host, &runner).unwrap();
        let and = |more| [&RIGHT[..], &[more]].concat();
        let wrong = [
            vec![], vec![RIGHT[0]], vec![RIGHT[1]], and(("eva-d", MICROPHONE)), and(("eva-d", FOREIGN_LIBRARY)), and(("eva-ears", MICROPHONE)),
        ];
        for may in wrong {
            let other = Fake { version: "1.2.3", may: may.clone(), ..Fake::default() };
            assert!(check_app(&app, "1.2.3", &host, &other).unwrap_err().contains("only the app itself"), "{may:?}");
        }
        assert!(check_app(&app, "1.2.4", &host, &runner).unwrap_err().contains("eva inside the app"));
        host.home_paths.push("/home/someone".into());
        assert!(check_app(&app, "1.2.3", &host, &runner).unwrap_err().contains("home folder"));
    }
}
