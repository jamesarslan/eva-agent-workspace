//! The .deb and .rpm packages, made from a checked Linux bundle.
//!
//! Both formats are small, so they are written here: the release needs no `rpmbuild` or `fpm`,
//! and the programs in the packages are the same bytes as in the bundle.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::{Compression, GzBuilder};

use crate::archive::{sha256_hex, MODE_EXECUTABLE, MODE_REGULAR};
use crate::check::{check_bundle, LICENCE_FILENAMES};
use crate::notices::NOTICES_FILENAME;
use crate::runner::SHIPPED_BINS;

const SUMMARY: &str = "Works on a problem until your own test passes, or says that it still fails";
const DESCRIPTION: &str =
    "Say what is wrong and give the command that tests it. Eva works on it until the\ntest passes, or tells you that it still fails. The model can run on your own\ncomputer. She opens in a window of her own and works in the terminal.";
const HOMEPAGE: &str = "https://jamesarslan.github.io/eva-agent-workspace/";
const PROBLEMS: &str = "https://github.com/jamesarslan/eva-agent-workspace/issues";
const DOC_DIR: &str = "usr/share/doc/eva";

/// One file, or one folder that belongs to Eva alone, by its path without the first slash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackagedFile {
    pub path: String,
    pub data: Vec<u8>,
    /// Permission bits. A folder has `None`.
    pub mode: Option<u32>,
}

/// The names of one processor in both worlds.
fn architectures(arch: &str) -> Result<(&'static str, &'static str, u16), String> {
    match arch {
        "x86_64" => Ok(("amd64", "x86_64", 1)),
        "aarch64" => Ok(("arm64", "aarch64", 19)),
        other => Err(format!("there is no Linux package for the processor `{other}`")),
    }
}

/// Build both packages from `eva-<version>-linux-<arch>.tar.gz` into `out`.
pub fn build_linux_packages(root: &Path, bundle: &Path, out: &Path) -> Result<Vec<PathBuf>, String> {
    check_bundle(bundle)?;
    let name = bundle.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let (version, arch) = name
        .strip_prefix("eva-")
        .and_then(|rest| rest.strip_suffix(".tar.gz"))
        .and_then(|rest| rest.split_once("-linux-"))
        .ok_or_else(|| format!("`{name}` is not a Linux bundle"))?;
    let (deb_arch, rpm_arch, _) = architectures(arch)?;
    let (files, mtime) = package_files(root, bundle)?;
    let glibc = needed_glibc(files.iter().filter(|f| f.mode == Some(MODE_EXECUTABLE)).map(|f| f.data.as_slice()))
        .ok_or("the programs name no version of glibc")?;

    fs::create_dir_all(out).map_err(|e| format!("could not create `{}`: {e}", out.display()))?;
    let mut built = Vec::new();
    for (file, bytes) in [
        (format!("eva_{version}_{deb_arch}.deb"), deb(&files, version, arch, &glibc, mtime)?),
        (format!("eva-{version}-1.{rpm_arch}.rpm"), rpm(&files, version, arch, &glibc, mtime)?),
    ] {
        let path = out.join(file);
        fs::write(&path, bytes).map_err(|e| format!("could not write `{}`: {e}", path.display()))?;
        built.push(path);
    }
    Ok(built)
}

/// Everything a package installs, and the time the bundle was made.
fn package_files(root: &Path, bundle: &Path) -> Result<(Vec<PackagedFile>, u64), String> {
    let read = |path: PathBuf| fs::read(&path).map_err(|e| format!("could not read `{}`: {e}", path.display()));
    let mut files = vec![PackagedFile { path: DOC_DIR.into(), data: vec![], mode: None }];
    let mut mtime = 0;
    let packed = read(bundle.to_path_buf())?;
    let mut archive = tar::Archive::new(GzDecoder::new(packed.as_slice()));
    for entry in archive.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.display().to_string();
        let Some((_, path)) = path.split_once('/') else { continue };
        let (path, mode) = match path.strip_prefix("bin/") {
            Some(program) if SHIPPED_BINS.contains(&program) => (format!("usr/bin/{program}"), MODE_EXECUTABLE),
            // Debian looks for the licence under this name.
            None if LICENCE_FILENAMES.contains(&path) => (format!("{DOC_DIR}/copyright"), MODE_REGULAR),
            None if path == NOTICES_FILENAME => (format!("{DOC_DIR}/{NOTICES_FILENAME}"), MODE_REGULAR),
            _ => continue,
        };
        mtime = entry.header().mtime().map_err(|e| e.to_string())?;
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
        files.push(PackagedFile { path, data, mode: Some(mode) });
    }
    for (from, to) in [
        ("deploy/packaging/linux/eva.desktop", "usr/share/applications/eva.desktop"),
        ("deploy/packaging/linux/eva-d.service", "usr/lib/systemd/user/eva-d.service"),
        ("brand/png/eva-192.png", "usr/share/icons/hicolor/192x192/apps/eva.png"),
        ("brand/png/eva-512.png", "usr/share/icons/hicolor/512x512/apps/eva.png"),
    ] {
        files.push(PackagedFile { path: to.into(), data: read(root.join(from))?, mode: Some(MODE_REGULAR) });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let expected = SHIPPED_BINS.len() + 7;
    if files.len() != expected {
        return Err(format!("expected {expected} files for the packages, found {}", files.len()));
    }
    Ok((files, mtime))
}

/// The highest `GLIBC_2.x` that any of the programs names, as `2.x`.
fn needed_glibc<'a>(programs: impl Iterator<Item = &'a [u8]>) -> Option<String> {
    const MARK: &[u8] = b"GLIBC_2.";
    let minor = |program: &'a [u8]| {
        program.windows(MARK.len()).enumerate().filter(|(_, word)| *word == MARK).filter_map(move |(at, _)| {
            let digits = program[at + MARK.len()..].iter().take(4).take_while(|b| b.is_ascii_digit());
            digits.map(|b| *b as char).collect::<String>().parse::<u32>().ok()
        })
    };
    programs.flat_map(minor).max().map(|minor| format!("2.{minor}"))
}

/// `0.25.0-rc.1` comes before `0.25.0`, which both package systems write with a `~`.
fn package_version(version: &str) -> String {
    version.replace('-', "~")
}

fn gzip(data: &[u8], mtime: u64) -> Result<Vec<u8>, String> {
    let mut gz: GzEncoder<Vec<u8>> = GzBuilder::new().mtime(mtime as u32).write(Vec::new(), Compression::best());
    gz.write_all(data).and_then(|()| gz.finish()).map_err(|e| format!("could not compress: {e}"))
}

// ---- Debian: an `ar` file with two small tar files in it ----

fn deb(files: &[PackagedFile], version: &str, arch: &str, glibc: &str, mtime: u64) -> Result<Vec<u8>, String> {
    let control = PackagedFile {
        path: "control".into(),
        data: deb_control(files, version, arch, glibc)?.into_bytes(),
        mode: Some(MODE_REGULAR),
    };
    let mut out = b"!<arch>\n".to_vec();
    for (name, data) in [
        ("debian-binary", b"2.0\n".to_vec()),
        ("control.tar.gz", gzip(&deb_tar(&[control], mtime)?, mtime)?),
        ("data.tar.gz", gzip(&deb_tar(files, mtime)?, mtime)?),
    ] {
        out.extend(format!("{name:<16}{mtime:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, "100644", data.len()).bytes());
        out.extend(&data);
        if data.len() % 2 == 1 {
            out.push(b'\n');
        }
    }
    Ok(out)
}

fn deb_control(files: &[PackagedFile], version: &str, arch: &str, glibc: &str) -> Result<String, String> {
    let kib: usize = files.iter().map(|f| f.data.len().div_ceil(1024)).sum();
    Ok(format!(
        "Package: eva\n\
         Version: {}\n\
         Section: utils\n\
         Priority: optional\n\
         Architecture: {}\n\
         Installed-Size: {kib}\n\
         Depends: libc6 (>= {glibc}), libgcc-s1\n\
         Recommends: libnotify-bin\n\
         Maintainer: Eva contributors\n\
         Bugs: {PROBLEMS}\n\
         Homepage: {HOMEPAGE}\n\
         Description: {SUMMARY}\n {}\n",
        package_version(version),
        architectures(arch)?.0,
        DESCRIPTION.replace('\n', "\n ")
    ))
}

/// Debian wants every folder on the way, and names that start with `./`.
fn deb_tar(files: &[PackagedFile], mtime: u64) -> Result<Vec<u8>, String> {
    let mut tar = tar::Builder::new(Vec::new());
    let mut seen = vec![String::new()];
    let mut add = |path: &str, data: &[u8], mode: Option<u32>| {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(if mode.is_some() { tar::EntryType::Regular } else { tar::EntryType::Directory });
        header.set_mode(mode.unwrap_or(MODE_EXECUTABLE));
        header.set_mtime(mtime);
        header.set_size(data.len() as u64);
        header.set_username("root").and_then(|()| header.set_groupname("root"))?;
        // `append_data` would take the `./` away.
        let name = format!("./{path}{}", if mode.is_none() && !path.is_empty() { "/" } else { "" });
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_cksum();
        tar.append(&header, data)
    };
    add("", &[], None).map_err(|e| e.to_string())?;
    for file in files {
        let folders = file.path.match_indices('/').map(|(at, _)| &file.path[..at]);
        for folder in folders.chain(file.mode.is_none().then_some(file.path.as_str())) {
            if !seen.iter().any(|s| s == folder) {
                add(folder, &[], None).map_err(|e| e.to_string())?;
                seen.push(folder.to_owned());
            }
        }
        if file.mode.is_some() {
            add(&file.path, &file.data, file.mode).map_err(|e| e.to_string())?;
        }
    }
    tar.into_inner().map_err(|e| e.to_string())
}

// ---- RPM: a fixed lead, a header with checksums, a header that describes the package, a cpio ----

enum Value {
    Text(String),
    Texts(Vec<String>),
    /// A text that may be translated.
    Phrase(String),
    Small(Vec<u16>),
    Numbers(Vec<u32>),
}

/// The signature header and the main header each cover themselves with one of these.
const REGION_SIGNATURE: u32 = 62;
const REGION_MAIN: u32 = 63;

fn rpm(files: &[PackagedFile], version: &str, arch: &str, glibc: &str, mtime: u64) -> Result<Vec<u8>, String> {
    let (_, rpm_arch, arch_number) = architectures(arch)?;
    let version = package_version(version);
    let cpio = cpio(files, mtime);
    let payload = gzip(&cpio, mtime)?;
    let main = rpm_header(REGION_MAIN, rpm_tags(files, &version, rpm_arch, glibc, mtime, &sha256_hex(&payload)));
    let mut signature = rpm_header(
        REGION_SIGNATURE,
        vec![
            (273, Value::Text(sha256_hex(&main))),
            (1000, Value::Numbers(vec![(main.len() + payload.len()) as u32])),
            (1007, Value::Numbers(vec![cpio.len() as u32])),
        ],
    );
    signature.resize(signature.len().next_multiple_of(8), 0);

    let mut out = vec![0xed, 0xab, 0xee, 0xdb, 3, 0, 0, 0];
    out.extend(arch_number.to_be_bytes());
    let mut name = format!("eva-{version}-1").into_bytes();
    name.resize(66, 0);
    out.extend(name);
    // Linux, and a header with checksums after this one.
    out.extend([0, 1, 0, 5]);
    out.resize(96, 0);
    for part in [signature, main, payload] {
        out.extend(part);
    }
    Ok(out)
}

fn rpm_tags(files: &[PackagedFile], version: &str, arch: &str, glibc: &str, mtime: u64, payload: &str) -> Vec<(u32, Value)> {
    use Value::{Numbers, Phrase, Small, Text, Texts};
    const EQUAL: u32 = 1 << 3;
    const LESS_OR_EQUAL: u32 = 1 << 1 | EQUAL;
    const RPMLIB: u32 = 1 << 24;

    let text = |words: &str| Text(words.into());
    let each = |of: &dyn Fn(&PackagedFile) -> u32| Numbers(files.iter().map(of).collect());
    let all = |word: &str| Texts(vec![word.into(); files.len()]);
    let split = |file: &PackagedFile| {
        let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        (format!("/{folder}/"), name.to_owned())
    };
    let mut folders: Vec<String> = files.iter().map(|f| split(f).0).collect();
    folders.dedup();

    let mut needs = vec![
        (format!("libc.so.6(GLIBC_{glibc})(64bit)"), String::new(), 0),
        ("libgcc_s.so.1()(64bit)".into(), String::new(), 0),
    ];
    for (feature, since) in [("CompressedFileNames", "3.0.4-1"), ("FileDigests", "4.6.0-1"), ("PayloadFilesHavePrefix", "4.0-1"), ("TildeInVersions", "4.10.0-1")] {
        needs.push((format!("rpmlib({feature})"), since.into(), RPMLIB | LESS_OR_EQUAL));
    }
    let own = format!("{version}-1");

    vec![
        (100, Texts(vec!["C".into()])),
        (1000, text("eva")),
        (1001, text(version)),
        (1002, text("1")),
        (1004, Phrase(SUMMARY.into())),
        (1005, Phrase(DESCRIPTION.into())),
        (1006, Numbers(vec![mtime as u32])),
        (1007, text("localhost")),
        (1009, Numbers(vec![files.iter().map(|f| f.data.len() as u32).sum()])),
        (1014, text("MIT")),
        (1016, Phrase("Applications/Productivity".into())),
        (1020, text(HOMEPAGE)),
        (1021, text("linux")),
        (1022, text(arch)),
        (1028, each(&|f| f.data.len() as u32)),
        (1030, Small(files.iter().map(rpm_mode).collect())),
        (1033, Small(vec![0; files.len()])),
        (1034, each(&|_| mtime as u32)),
        (1035, Texts(files.iter().map(|f| f.mode.map_or(String::new(), |_| sha256_hex(&f.data))).collect())),
        (1036, all("")),
        (1037, each(&|f| if f.path.ends_with("/copyright") { 1 << 7 } else if f.path.starts_with("usr/share/doc/") && f.mode.is_some() { 1 << 1 } else { 0 })),
        (1039, all("root")),
        (1040, all("root")),
        (1044, Text(format!("eva-{own}.src.rpm"))),
        (1045, each(&|_| u32::MAX)),
        (1047, Texts(vec!["eva".into()])),
        (1048, Numbers(needs.iter().map(|n| n.2).collect())),
        (1049, Texts(needs.iter().map(|n| n.0.clone()).collect())),
        (1050, Texts(needs.iter().map(|n| n.1.clone()).collect())),
        (1095, each(&|_| 1)),
        (1096, Numbers((1..=files.len() as u32).collect())),
        (1097, all("")),
        (1112, Numbers(vec![EQUAL])),
        (1113, Texts(vec![own])),
        (1116, each(&|f| folders.iter().position(|folder| *folder == split(f).0).unwrap_or_default() as u32)),
        (1117, Texts(files.iter().map(|f| split(f).1).collect())),
        (1118, Texts(folders.clone())),
        (1124, text("cpio")),
        (1125, text("gzip")),
        (1126, text("9")),
        (5011, Numbers(vec![8])),
        (5012, text(PROBLEMS)),
        (5046, Texts(vec!["libnotify".into()])),
        (5047, Texts(vec![String::new()])),
        (5048, Numbers(vec![0])),
        (5092, Texts(vec![payload.into()])),
        (5093, Numbers(vec![8])),
    ]
}

fn rpm_mode(file: &PackagedFile) -> u16 {
    match file.mode {
        Some(mode) => 0o100_000 | mode as u16,
        None => 0o040_755,
    }
}

/// `tags` must be in order. The store ends with a note that covers the whole index.
fn rpm_header(region: u32, tags: Vec<(u32, Value)>) -> Vec<u8> {
    let (mut index, mut store) = (Vec::new(), Vec::new());
    let entries = tags.len() as u32 + 1;
    for (tag, value) in tags {
        let (kind, align, count, bytes) = match value {
            Value::Text(text) => (6, 1, 1, zero_ended(&[text])),
            Value::Texts(texts) => (8, 1, texts.len(), zero_ended(&texts)),
            Value::Phrase(text) => (9, 1, 1, zero_ended(&[text])),
            Value::Small(numbers) => (3, 2, numbers.len(), numbers.iter().flat_map(|n| n.to_be_bytes()).collect()),
            Value::Numbers(numbers) => (4, 4, numbers.len(), numbers.iter().flat_map(|n| n.to_be_bytes()).collect()),
        };
        store.resize(store.len().next_multiple_of(align), 0);
        for number in [tag, kind, store.len() as u32, count as u32] {
            index.extend(number.to_be_bytes());
        }
        store.extend(bytes);
    }
    let end = store.len() as u32;
    for number in [region, 7, (entries * 16).wrapping_neg(), 16] {
        store.extend(number.to_be_bytes());
    }
    let mut out = vec![0x8e, 0xad, 0xe8, 1, 0, 0, 0, 0];
    for number in [entries, store.len() as u32, region, 7, end, 16] {
        out.extend(number.to_be_bytes());
    }
    out.extend(index);
    out.extend(store);
    out
}

fn zero_ended(texts: &[String]) -> Vec<u8> {
    texts.iter().flat_map(|text| text.bytes().chain([0])).collect()
}

fn cpio(files: &[PackagedFile], mtime: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let mut add = |number: usize, name: &str, mode: u32, mtime: u64, data: &[u8]| {
        let links = if mode & 0o040_000 != 0 { 2 } else { 1 };
        out.extend(b"070701");
        for field in [number, mode as usize, 0, 0, links, mtime as usize, data.len(), 0, 0, 0, 0, name.len() + 1, 0] {
            out.extend(format!("{field:08x}").bytes());
        }
        out.extend(name.bytes().chain([0]));
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    };
    for (i, file) in files.iter().enumerate() {
        add(i + 1, &format!("./{}", file.path), rpm_mode(file).into(), mtime, &file.data);
    }
    add(0, "TRAILER!!!", 0, 0, &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<PackagedFile> {
        let file = |path: &str, data: &[u8], mode| PackagedFile { path: path.into(), data: data.into(), mode };
        vec![
            file("usr/bin/eva", b"\x7fELF GLIBC_2.17\0GLIBC_2.35\0GLIBC_2.4\0", Some(MODE_EXECUTABLE)),
            file(DOC_DIR, b"", None),
            file("usr/share/doc/eva/copyright", b"Licence\n", Some(MODE_REGULAR)),
        ]
    }

    #[test]
    fn the_needed_glibc_is_the_highest_one_named() {
        let files = files();
        assert_eq!(needed_glibc(files.iter().map(|f| f.data.as_slice())).as_deref(), Some("2.35"));
        assert_eq!(needed_glibc([b"nothing".as_slice()].into_iter()), None);
    }

    #[test]
    fn a_debian_package_holds_the_folders_on_the_way_and_the_same_bytes() {
        let deb = deb(&files(), "0.25.0-rc.1", "aarch64", "2.35", 1_700_000_000).unwrap();
        assert!(deb.starts_with(b"!<arch>\ndebian-binary   1700000000  0     0     100644  4         `\n2.0\n"));
        let data = deb.windows(11).position(|w| w == b"data.tar.gz").unwrap() + 60;
        let mut names = Vec::new();
        for entry in tar::Archive::new(GzDecoder::new(&deb[data..])).entries().unwrap() {
            let mut entry = entry.unwrap();
            let name = String::from_utf8(entry.path_bytes().into_owned()).unwrap();
            if name == "./usr/bin/eva" {
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).unwrap();
                assert_eq!((bytes, entry.header().mode().unwrap()), (files()[0].data.clone(), 0o755));
            }
            names.push(name);
        }
        assert_eq!(
            names,
            ["./", "./usr/", "./usr/bin/", "./usr/bin/eva", "./usr/share/", "./usr/share/doc/", "./usr/share/doc/eva/", "./usr/share/doc/eva/copyright"]
        );
        let control = deb_control(&files(), "0.25.0-rc.1", "aarch64", "2.35").unwrap();
        for line in ["Version: 0.25.0~rc.1\n", "Architecture: arm64\n", "Depends: libc6 (>= 2.35), libgcc-s1\n"] {
            assert!(control.contains(line), "{control}");
        }
    }

    #[test]
    fn an_rpm_package_covers_its_header_and_its_content_with_checksums() {
        let rpm = rpm(&files(), "0.25.0", "x86_64", "2.35", 1_700_000_000).unwrap();
        assert_eq!(&rpm[..4], [0xed, 0xab, 0xee, 0xdb]);
        assert!(rpm[10..].starts_with(b"eva-0.25.0-1\0"));
        let number = |at: usize| u32::from_be_bytes(rpm[at..at + 4].try_into().unwrap()) as usize;
        let length = |at: usize| 16 + number(at + 8) * 16 + number(at + 12);
        let main = (96 + length(96)).next_multiple_of(8);
        assert_eq!(&rpm[main..main + 4], [0x8e, 0xad, 0xe8, 1]);
        let payload = main + length(main);
        let holds = |part: &[u8], word: &str| part.windows(word.len()).any(|w| w == word.as_bytes());
        assert!(holds(&rpm[96..main], &sha256_hex(&rpm[main..payload])));
        assert!(holds(&rpm[main..payload], &sha256_hex(&rpm[payload..])));
        assert!(holds(&rpm[main..payload], "libc.so.6(GLIBC_2.35)(64bit)"));

        let mut cpio = Vec::new();
        GzDecoder::new(&rpm[payload..]).read_to_end(&mut cpio).unwrap();
        assert_eq!(cpio.len() % 4, 0);
        assert!(holds(&cpio, "./usr/bin/eva\0") && holds(&cpio, "TRAILER!!!\0"));
    }

    #[test]
    fn the_menu_entry_and_the_unit_start_the_installed_programs() {
        let root = crate::workspace_root().unwrap();
        // Git can give the lines of a text another end on Windows.
        let read = |name| fs::read_to_string(root.join("deploy/packaging/linux").join(name)).unwrap().replace("\r\n", "\n");
        let entry = read("eva.desktop");
        for line in ["Exec=/usr/bin/eva open --app --start\n", "Icon=eva\n", "Terminal=false\n", "Type=Application\n"] {
            assert!(entry.contains(line), "{line}");
        }
        let unit = read("eva-d.service");
        for line in ["ExecStart=/usr/bin/eva-d\n", "ConditionPathExists=/usr/bin/eva-d\n", "WantedBy=default.target\n"] {
            assert!(unit.contains(line), "{line}");
        }
    }
}
