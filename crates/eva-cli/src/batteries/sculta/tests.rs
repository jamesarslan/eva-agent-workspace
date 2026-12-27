use super::*;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::cell::RefCell;
use std::collections::VecDeque;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

enum FakeAction {
    Ok {
        bytes: Vec<u8>,
        content_length: Option<u64>,
    },
    Redirect(String),
    Status(u16),
}

struct FakeSource {
    steps: RefCell<VecDeque<(String, FakeAction)>>,
    seen: RefCell<Vec<String>>,
}

impl FakeSource {
    fn new(steps: Vec<(String, FakeAction)>) -> Self {
        Self {
            steps: RefCell::new(steps.into()),
            seen: RefCell::new(Vec::new()),
        }
    }
}

impl Source for FakeSource {
    fn get(&self, url: &str) -> Result<FetchStep, String> {
        self.seen.borrow_mut().push(url.to_string());
        let (expected, action) = self
            .steps
            .borrow_mut()
            .pop_front()
            .expect("unexpected extra HTTP request");
        assert_eq!(url, expected, "unexpected request URL");
        match action {
            FakeAction::Ok {
                bytes,
                content_length,
            } => Ok(FetchStep::Ok {
                body: Box::new(Cursor::new(bytes)),
                content_length,
            }),
            FakeAction::Redirect(location) => Ok(FetchStep::Redirect(location)),
            FakeAction::Status(status) => Ok(FetchStep::Status(status)),
        }
    }
}

fn build_tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    {
        let mut builder = tar::Builder::new(&mut encoder);
        for &(name, body) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(EntryType::Regular);
            header.set_size(body.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, name, body).unwrap();
        }
        builder.finish().unwrap();
    }
    encoder.finish().unwrap()
}

fn build_raw_tar_gz(entries: &[(&str, &[u8], EntryType, Option<&str>)]) -> Vec<u8> {
    let mut raw_tar = Vec::new();
    for &(name, body, entry_type, link_target) in entries {
        let mut header = [0u8; 512];
        let nb = name.as_bytes();
        header[..nb.len().min(100)].copy_from_slice(&nb[..nb.len().min(100)]);
        header[100..108].copy_from_slice(b"0000755\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size_octal = format!("{:011o}\0", body.len());
        header[124..136].copy_from_slice(size_octal.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = entry_type.as_byte();
        if let Some(target) = link_target {
            let tb = target.as_bytes();
            header[157..157 + tb.len().min(100)].copy_from_slice(&tb[..tb.len().min(100)]);
        }
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let cksum: u32 = header.iter().map(|&b| b as u32).sum();
        let cksum_str = format!("{cksum:06o}\0 ");
        header[148..156].copy_from_slice(cksum_str.as_bytes());
        raw_tar.extend_from_slice(&header);
        raw_tar.extend_from_slice(body);
        let rem = body.len() % 512;
        if rem != 0 {
            raw_tar.resize(raw_tar.len() + (512 - rem), 0);
        }
    }
    raw_tar.resize(raw_tar.len() + 1024, 0);
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw_tar).unwrap();
    encoder.finish().unwrap()
}

fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for &(name, body) in entries {
            writer.start_file(name, opts).unwrap();
            writer.write_all(body).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

struct TestRelease {
    target: &'static str,
    archive_kind: ArchiveKind,
    archive_len: u64,
    archive_sha256: String,
    cli_name: &'static str,
    cli_len: u64,
    cli_sha256: String,
    members: [Member<'static>; 2],
}

impl TestRelease {
    fn new(
        target: &'static str,
        archive_kind: ArchiveKind,
        archive_bytes: &[u8],
        cli_name: &'static str,
        cli_bytes: &[u8],
        mcp_name: &'static str,
        mcp_len: u64,
    ) -> Self {
        Self {
            target,
            archive_kind,
            archive_len: archive_bytes.len() as u64,
            archive_sha256: sha256_hex(archive_bytes),
            cli_name,
            cli_len: cli_bytes.len() as u64,
            cli_sha256: sha256_hex(cli_bytes),
            members: [
                Member {
                    name: cli_name,
                    size: cli_bytes.len() as u64,
                },
                Member {
                    name: mcp_name,
                    size: mcp_len,
                },
            ],
        }
    }

    fn as_release(&self) -> Release<'_> {
        Release {
            target: self.target,
            archive_kind: self.archive_kind,
            archive_len: self.archive_len,
            archive_sha256: &self.archive_sha256,
            cli_name: self.cli_name,
            cli_len: self.cli_len,
            cli_sha256: &self.cli_sha256,
            members: &self.members,
        }
    }
}

#[test]
fn pinned_releases_match_verified_metadata() {
    assert_eq!(RELEASES.len(), 5);
    let expected: &[(
        &str,
        ArchiveKind,
        u64,
        &str,
        &str,
        u64,
        &str,
        &[(&str, u64)],
    )] = &[
        (
            "macos-aarch64",
            ArchiveKind::TarGz,
            5_618_962,
            "2b716db7aa8a5c8d9ea62dedef3061edc72f3fa901c6db7712acef8a886c61db",
            "sculta",
            5_547_664,
            "9484e666d458ed818d4321fc40791a1c0df8aac7cd284b370ff2d98e394c341a",
            &[("sculta", 5_547_664), ("sculta-mcp", 5_349_136)],
        ),
        (
            "linux-x86_64-musl",
            ArchiveKind::TarGz,
            6_748_125,
            "21dab1a66b001a521b266c1b82877d50501f5e684f0ff15185d5ae989104d10d",
            "sculta",
            7_346_184,
            "d3bc1158380f010875fdbbeee04011630f69a3f8369b557be520b28473fac797",
            &[("sculta", 7_346_184), ("sculta-mcp", 7_104_552)],
        ),
        (
            "windows-x86_64",
            ArchiveKind::Zip,
            7_083_116,
            "34cb428eb7bfc8f0e9391e2efd12511395beeaa3183711d9cf2ead05947faf47",
            "sculta.exe",
            8_516_608,
            "94a038da7e9868b0b98cf42176a766965d8a6b55904fa8372da569d49391a947",
            &[("sculta.exe", 8_516_608), ("sculta-mcp.exe", 8_236_032)],
        ),
        (
            "linux-aarch64-musl",
            ArchiveKind::TarGz,
            5_829_950,
            "0e2cc8826fbde80d574904ae45d0b5c75a0caa07cf60f386275ad9edf77e4a6f",
            "sculta",
            5_547_512,
            "e277cc11f242b400b1c31ab757cfad8be2d5c2174a953e95aa9fdf425c5b387c",
            &[("sculta", 5_547_512), ("sculta-mcp", 5_350_936)],
        ),
        (
            "macos-x86_64",
            ArchiveKind::TarGz,
            6_315_092,
            "d4dc8c96ecd2ee7f537faac6452457b242644ac4697608940a7555526304956e",
            "sculta",
            6_696_560,
            "84b78b18bd5944521754a877028753eb4d9363aa98747f49051d368f60b9ebd1",
            &[("sculta", 6_696_560), ("sculta-mcp", 6_470_896)],
        ),
    ];

    for (actual, &(target, kind, alen, asha, cname, clen, csha, members)) in
        RELEASES.iter().zip(expected.iter())
    {
        assert_eq!(actual.target, target);
        assert_eq!(actual.archive_kind, kind);
        assert_eq!(actual.archive_len, alen);
        assert_eq!(actual.archive_sha256, asha);
        assert_eq!(actual.cli_name, cname);
        assert_eq!(actual.cli_len, clen);
        assert_eq!(actual.cli_sha256, csha);
        let actual_members: Vec<(&str, u64)> =
            actual.members.iter().map(|m| (m.name, m.size)).collect();
        assert_eq!(actual_members, members);
        let ext = if kind == ArchiveKind::Zip {
            "zip"
        } else {
            "tar.gz"
        };
        assert_eq!(
            actual.url(),
            format!("https://github.com/wrong-nebula/sculta/releases/download/v0.5.1/sculta-{target}.{ext}")
        );
    }

    assert_eq!(
        release_for("macos", "aarch64").unwrap().target,
        "macos-aarch64"
    );
    assert_eq!(
        release_for("macos", "x86_64").unwrap().target,
        "macos-x86_64"
    );
    assert_eq!(
        release_for("linux", "x86_64").unwrap().target,
        "linux-x86_64-musl"
    );
    assert_eq!(
        release_for("linux", "aarch64").unwrap().target,
        "linux-aarch64-musl"
    );
    assert_eq!(
        release_for("windows", "x86_64").unwrap().target,
        "windows-x86_64"
    );
    assert!(release_for("windows", "aarch64").is_none());
    assert!(release_for("freebsd", "x86_64").is_none());
    assert!(release_for("linux", "riscv64").is_none());
}

#[test]
fn tar_gz_lifecycle_installs_only_cli_verifies_and_removes_cleanly() {
    let data = tempfile::tempdir().unwrap();
    let cli = b"synthetic-sculta-cli-v0.5.1";
    let mcp = b"synthetic-sculta-mcp-never-install";
    let archive = build_tar_gz(&[("sculta", cli), ("sculta-mcp", mcp)]);
    let owned = TestRelease::new(
        "linux-x86_64-musl",
        ArchiveKind::TarGz,
        &archive,
        "sculta",
        cli,
        "sculta-mcp",
        mcp.len() as u64,
    );
    let release = owned.as_release();

    assert!(!installed_for(data.path(), &release));
    let err = executable_for(data.path(), &release).unwrap_err();
    assert!(err.contains(INSTALL_CMD), "{err}");
    let (state, _, offer, _) = look_for(data.path(), Some(&release));
    assert_eq!(state, State::Missing);
    assert!(offer.is_some());
    assert_eq!(
        fs::read_dir(data.path()).unwrap().count(),
        0,
        "inspect writes nothing"
    );

    let redirect_url = "https://release-assets.githubusercontent.com/github-production-release-asset-1/2?sig=SENSITIVE_KEY";
    let source = FakeSource::new(vec![
        (
            release.url(),
            FakeAction::Redirect(redirect_url.to_string()),
        ),
        (
            redirect_url.to_string(),
            FakeAction::Ok {
                bytes: archive.clone(),
                content_length: Some(archive.len() as u64),
            },
        ),
    ]);

    let part = install_from(data.path(), &release, &source).unwrap();
    assert_eq!(part, "sculta:0.5.1:linux-x86_64-musl");
    assert_eq!(
        source.seen.borrow().as_slice(),
        [release.url(), redirect_url.to_string()].as_slice()
    );

    assert!(installed_for(data.path(), &release));
    let exe = executable_for(data.path(), &release).unwrap();
    assert!(exe.is_absolute());
    assert_eq!(
        exe,
        data.path()
            .join("tools/sculta/0.5.1/linux-x86_64-musl/sculta")
    );
    assert_eq!(fs::read(&exe).unwrap(), cli);
    assert!(
        !exe.parent().unwrap().join("sculta-mcp").exists(),
        "MCP member must never be installed"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file_mode = fs::symlink_metadata(&exe).unwrap().permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o700);
        let dir_mode = fs::symlink_metadata(exe.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
    }

    // No clobber: installing again while the file exists must refuse without touching it.
    let unused_source = FakeSource::new(vec![]);
    let clobber = install_from(data.path(), &release, &unused_source).unwrap_err();
    assert!(clobber.contains("overwrite"), "{clobber}");

    // Clean removal removes the binary and empty Eva-owned directories.
    remove_part_from(data.path(), &part, &[release]).unwrap();
    assert!(!exe.exists());
    assert!(!data.path().join("tools").exists());
    assert!(data.path().is_dir());
    assert!(!installed_for(data.path(), &release));
}

#[test]
fn zip_lifecycle_installs_only_windows_cli_and_removes_cleanly() {
    let data = tempfile::tempdir().unwrap();
    let cli = b"MZ-synthetic-sculta-exe";
    let mcp = b"MZ-synthetic-sculta-mcp-exe";
    let archive = build_zip(&[("sculta.exe", cli), ("sculta-mcp.exe", mcp)]);
    let owned = TestRelease::new(
        "windows-x86_64",
        ArchiveKind::Zip,
        &archive,
        "sculta.exe",
        cli,
        "sculta-mcp.exe",
        mcp.len() as u64,
    );
    let release = owned.as_release();

    let source = FakeSource::new(vec![(
        release.url(),
        FakeAction::Ok {
            bytes: archive,
            content_length: None,
        },
    )]);
    let part = install_from(data.path(), &release, &source).unwrap();
    assert_eq!(part, "sculta:0.5.1:windows-x86_64");
    let exe = executable_for(data.path(), &release).unwrap();
    assert_eq!(
        exe,
        data.path()
            .join("tools/sculta/0.5.1/windows-x86_64/sculta.exe")
    );
    assert!(!exe.parent().unwrap().join("sculta-mcp.exe").exists());
    remove_part_from(data.path(), &part, &[release]).unwrap();
    assert!(!data.path().join("tools").exists());
}

#[test]
fn redirect_validation_rejects_unsafe_targets_and_never_leaks_urls_or_keys() {
    let data = tempfile::tempdir().unwrap();
    let cli = b"cli-bytes";
    let mcp = b"mcp-bytes";
    let archive = build_tar_gz(&[("sculta", cli), ("sculta-mcp", mcp)]);
    let owned = TestRelease::new(
        "macos-aarch64",
        ArchiveKind::TarGz,
        &archive,
        "sculta",
        cli,
        "sculta-mcp",
        mcp.len() as u64,
    );
    let release = owned.as_release();

    let bad_redirects = [
        "http://release-assets.githubusercontent.com/asset?sig=TOP_SECRET_KEY",
        "https://evil.example.com/sculta.tar.gz?token=TOP_SECRET_KEY",
        "https://release-assets.githubusercontent.com@evil.example.com/a?sig=TOP_SECRET_KEY",
        "https://release-assets.githubusercontent.com.evil.example.com/a?sig=TOP_SECRET_KEY",
        "https://release-assets.githubusercontent.com:8443/a?sig=TOP_SECRET_KEY",
        "https://github.com/other/repo?sig=TOP_SECRET_KEY",
        "/relative/path?sig=TOP_SECRET_KEY",
        "//release-assets.githubusercontent.com/a?sig=TOP_SECRET_KEY",
        "https://release-assets.githubusercontent.com/a/../b?sig=TOP_SECRET_KEY",
    ];

    for target in bad_redirects {
        let source = FakeSource::new(vec![(
            release.url(),
            FakeAction::Redirect(target.to_string()),
        )]);
        let err = install_from(data.path(), &release, &source).unwrap_err();
        assert!(!err.contains("TOP_SECRET_KEY"), "leaked secret in: {err}");
        assert!(!err.contains("evil.example.com"), "leaked host in: {err}");
        assert!(
            !err.contains("release-assets.githubusercontent.com"),
            "leaked redirect host in: {err}"
        );
    }

    // Redirect loop exceeds MAX_REDIRECTS without leaking URL or key.
    let hop1 = "https://release-assets.githubusercontent.com/1?sig=TOP_SECRET_KEY";
    let hop2 = "https://release-assets.githubusercontent.com/2?sig=TOP_SECRET_KEY";
    let hop3 = "https://release-assets.githubusercontent.com/3?sig=TOP_SECRET_KEY";
    let loop_source = FakeSource::new(vec![
        (release.url(), FakeAction::Redirect(hop1.to_string())),
        (hop1.to_string(), FakeAction::Redirect(hop2.to_string())),
        (hop2.to_string(), FakeAction::Redirect(hop3.to_string())),
    ]);
    let err = install_from(data.path(), &release, &loop_source).unwrap_err();
    assert!(!err.contains("TOP_SECRET_KEY"), "{err}");
    assert!(
        !err.contains("release-assets.githubusercontent.com"),
        "{err}"
    );

    // HTTP error status on redirect target must not leak the redirect URL or key.
    let status_source = FakeSource::new(vec![
        (release.url(), FakeAction::Redirect(hop1.to_string())),
        (hop1.to_string(), FakeAction::Status(403)),
    ]);
    let err = install_from(data.path(), &release, &status_source).unwrap_err();
    assert!(err.contains("403"), "{err}");
    assert!(!err.contains("TOP_SECRET_KEY"), "{err}");
    assert!(
        !err.contains("release-assets.githubusercontent.com"),
        "{err}"
    );
}

#[test]
fn archive_size_and_sha256_are_checked_before_parsing() {
    let data = tempfile::tempdir().unwrap();
    let cli = b"cli-body";
    let mcp = b"mcp-body";
    let archive = build_tar_gz(&[("sculta", cli), ("sculta-mcp", mcp)]);
    let owned = TestRelease::new(
        "macos-x86_64",
        ArchiveKind::TarGz,
        &archive,
        "sculta",
        cli,
        "sculta-mcp",
        mcp.len() as u64,
    );
    let release = owned.as_release();

    // Wrong Content-Length header rejected immediately.
    let bad_cl = FakeSource::new(vec![(
        release.url(),
        FakeAction::Ok {
            bytes: archive.clone(),
            content_length: Some(archive.len() as u64 + 1),
        },
    )]);
    assert!(install_from(data.path(), &release, &bad_cl)
        .unwrap_err()
        .contains("expected size"));

    // Truncated stream rejected.
    let short = FakeSource::new(vec![(
        release.url(),
        FakeAction::Ok {
            bytes: archive[..archive.len() - 1].to_vec(),
            content_length: None,
        },
    )]);
    assert!(install_from(data.path(), &release, &short)
        .unwrap_err()
        .contains("expected size"));

    // Oversized stream rejected.
    let mut oversized = archive.clone();
    oversized.push(0);
    let long = FakeSource::new(vec![(
        release.url(),
        FakeAction::Ok {
            bytes: oversized,
            content_length: None,
        },
    )]);
    assert!(install_from(data.path(), &release, &long)
        .unwrap_err()
        .contains("expected size"));

    // Same length, wrong SHA-256 rejected before parsing.
    let mut tampered = vec![b'X'; archive.len()];
    tampered[0] ^= 0xff;
    let bad_hash = FakeSource::new(vec![(
        release.url(),
        FakeAction::Ok {
            bytes: tampered,
            content_length: Some(archive.len() as u64),
        },
    )]);
    assert!(install_from(data.path(), &release, &bad_hash)
        .unwrap_err()
        .contains("SHA-256"));
}

#[test]
fn tar_gz_and_zip_reject_links_paths_unexpected_members_and_mismatches() {
    let cli = b"cli-data";
    let mcp = b"mcp-data";
    let good_tar = build_tar_gz(&[("sculta", cli), ("sculta-mcp", mcp)]);
    let owned_tar = TestRelease::new(
        "linux-aarch64-musl",
        ArchiveKind::TarGz,
        &good_tar,
        "sculta",
        cli,
        "sculta-mcp",
        mcp.len() as u64,
    );
    let base_tar_rel = owned_tar.as_release();

    let bad_tars = [
        // Symlink entry
        build_raw_tar_gz(&[
            ("sculta", b"", EntryType::Symlink, Some("/bin/sh")),
            ("sculta-mcp", mcp, EntryType::Regular, None),
        ]),
        // Hardlink entry
        build_raw_tar_gz(&[
            ("sculta", b"", EntryType::Link, Some("sculta-mcp")),
            ("sculta-mcp", mcp, EntryType::Regular, None),
        ]),
        // Directory entry
        build_raw_tar_gz(&[
            ("dir", b"", EntryType::Directory, None),
            ("sculta", cli, EntryType::Regular, None),
            ("sculta-mcp", mcp, EntryType::Regular, None),
        ]),
        // Path traversal
        build_raw_tar_gz(&[
            ("../sculta", cli, EntryType::Regular, None),
            ("sculta-mcp", mcp, EntryType::Regular, None),
        ]),
        // Relative ./ prefix (not exact member)
        build_raw_tar_gz(&[
            ("./sculta", cli, EntryType::Regular, None),
            ("sculta-mcp", mcp, EntryType::Regular, None),
        ]),
        // Extra unexpected member
        build_tar_gz(&[("sculta", cli), ("sculta-mcp", mcp), ("extra", b"x")]),
        // Missing MCP member
        build_tar_gz(&[("sculta", cli)]),
        // Duplicate member
        build_tar_gz(&[("sculta", cli), ("sculta", cli)]),
        // Wrong MCP uncompressed length
        build_tar_gz(&[("sculta", cli), ("sculta-mcp", b"wrong-len-mcp")]),
        // Wrong CLI content (hash mismatch)
        build_tar_gz(&[("sculta", b"CLI-DATA"), ("sculta-mcp", mcp)]),
    ];

    for bad in &bad_tars {
        assert!(extract_from_tar_gz(bad, &base_tar_rel).is_err());
    }

    // Gzip decompression bomb exceeding BoundedReader limit.
    let bomb_body = vec![0u8; 256 * 1024];
    let bomb = build_tar_gz(&[("sculta", &bomb_body), ("sculta-mcp", mcp)]);
    assert!(extract_from_tar_gz(&bomb, &base_tar_rel).is_err());

    // Zip rejections
    let good_zip = build_zip(&[("sculta.exe", cli), ("sculta-mcp.exe", mcp)]);
    let owned_zip = TestRelease::new(
        "windows-x86_64",
        ArchiveKind::Zip,
        &good_zip,
        "sculta.exe",
        cli,
        "sculta-mcp.exe",
        mcp.len() as u64,
    );
    let base_zip_rel = owned_zip.as_release();

    let sym_zip = {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default();
            writer
                .add_symlink("sculta.exe", "../../outside", opts)
                .unwrap();
            writer.start_file("sculta-mcp.exe", opts).unwrap();
            writer.write_all(mcp).unwrap();
            writer.finish().unwrap();
        }
        cursor.into_inner()
    };

    let bad_zips = [
        sym_zip,
        build_zip(&[("../sculta.exe", cli), ("sculta-mcp.exe", mcp)]),
        build_zip(&[
            ("sculta.exe", cli),
            ("sculta-mcp.exe", mcp),
            ("extra.txt", b"x"),
        ]),
        build_zip(&[("sculta.exe", cli)]),
        build_zip(&[("sculta.exe", b"CLI-DATA"), ("sculta-mcp.exe", mcp)]),
        build_zip(&[("sculta.exe", cli), ("sculta-mcp.exe", b"different-len")]),
    ];
    for bad in &bad_zips {
        assert!(extract_from_zip(bad, &base_zip_rel).is_err());
    }
}

#[test]
fn removal_preserves_unknown_files_and_refuses_tampering_and_bad_parts() {
    let data = tempfile::tempdir().unwrap();
    let cli = b"pinned-cli-bytes";
    let mcp = b"pinned-mcp-bytes";
    let archive = build_tar_gz(&[("sculta", cli), ("sculta-mcp", mcp)]);
    let owned = TestRelease::new(
        "linux-x86_64-musl",
        ArchiveKind::TarGz,
        &archive,
        "sculta",
        cli,
        "sculta-mcp",
        mcp.len() as u64,
    );
    let release = owned.as_release();

    let install_once = || {
        let source = FakeSource::new(vec![(
            release.url(),
            FakeAction::Ok {
                bytes: archive.clone(),
                content_length: Some(archive.len() as u64),
            },
        )]);
        install_from(data.path(), &release, &source).unwrap()
    };

    let part = install_once();
    let exe = executable_for(data.path(), &release).unwrap();

    // Unknown files beside Sculta and in data/tools/other must be preserved.
    let sibling_unknown = exe.parent().unwrap().join("notes.txt");
    fs::write(&sibling_unknown, b"keep-me").unwrap();
    let other_tool = data.path().join("tools/other/keep.txt");
    fs::create_dir_all(other_tool.parent().unwrap()).unwrap();
    fs::write(&other_tool, b"keep-too").unwrap();

    remove_part_from(data.path(), &part, &[release]).unwrap();
    assert!(!exe.exists());
    assert_eq!(fs::read(&sibling_unknown).unwrap(), b"keep-me");
    assert_eq!(fs::read(&other_tool).unwrap(), b"keep-too");

    // Removing an already-absent valid part is fine.
    remove_part_from(data.path(), &part, &[release]).unwrap();

    // Bad recorded part names are refused without touching anything.
    for bad_part in [
        "sculta:",
        "sculta:0.4.0:linux-x86_64-musl",
        "sculta:0.5.1:../other",
        "sculta:0.5.1:unknown",
        "other:0.5.1:linux-x86_64-musl",
    ] {
        assert!(remove_part_from(data.path(), bad_part, &[release]).is_err());
    }
    assert!(other_tool.is_file());

    // Modified binary is refused by both executable() and remove_part().
    fs::remove_file(&sibling_unknown).unwrap();
    let part = install_once();
    fs::write(&exe, b"PINNED-CLI-BYTES").unwrap();
    assert!(
        installed_for(data.path(), &release),
        "cheap check only checks size/metadata"
    );
    let exec_err = executable_for(data.path(), &release).unwrap_err();
    assert!(exec_err.contains(INSTALL_CMD), "{exec_err}");
    assert!(remove_part_from(data.path(), &part, &[release]).is_err());
    assert_eq!(fs::read(&exe).unwrap(), b"PINNED-CLI-BYTES");
}

#[cfg(unix)]
#[test]
fn symlinks_hardlinks_and_unsafe_parents_are_refused() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let cli = b"pinned-unix-cli";
    let mcp = b"pinned-unix-mcp";
    let archive = build_tar_gz(&[("sculta", cli), ("sculta-mcp", mcp)]);
    let owned = TestRelease::new(
        "linux-x86_64-musl",
        ArchiveKind::TarGz,
        &archive,
        "sculta",
        cli,
        "sculta-mcp",
        mcp.len() as u64,
    );
    let release = owned.as_release();

    // 1. Symlink at the binary path.
    let data = tempfile::tempdir().unwrap();
    let victim = data.path().join("victim");
    fs::write(&victim, cli).unwrap();
    fs::set_permissions(&victim, fs::Permissions::from_mode(0o700)).unwrap();
    let target_dir = data.path().join("tools/sculta/0.5.1/linux-x86_64-musl");
    fs::create_dir_all(&target_dir).unwrap();
    symlink(&victim, target_dir.join("sculta")).unwrap();
    assert!(!installed_for(data.path(), &release));
    assert!(executable_for(data.path(), &release).is_err());
    assert!(install_from(data.path(), &release, &FakeSource::new(vec![])).is_err());
    assert!(remove_part_from(data.path(), &release.part_id(), &[release]).is_err());
    assert!(victim.is_file(), "symlink target must never be removed");

    // 2. Symlink in parent directory chain.
    let data2 = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir_all(data2.path().join("tools")).unwrap();
    symlink(outside.path(), data2.path().join("tools/sculta")).unwrap();
    assert!(!installed_for(data2.path(), &release));
    assert!(executable_for(data2.path(), &release).is_err());
    assert!(install_from(data2.path(), &release, &FakeSource::new(vec![])).is_err());
    assert!(remove_part_from(data2.path(), &release.part_id(), &[release]).is_err());

    // 3. Symlink as data root itself.
    let real_root = tempfile::tempdir().unwrap();
    let link_holder = tempfile::tempdir().unwrap();
    let data_link = link_holder.path().join("data-link");
    symlink(real_root.path(), &data_link).unwrap();
    assert!(!installed_for(&data_link, &release));
    assert!(executable_for(&data_link, &release).is_err());
    assert!(install_from(&data_link, &release, &FakeSource::new(vec![])).is_err());
    assert!(remove_part_from(&data_link, &release.part_id(), &[release]).is_err());

    // 4. World-writable parent directory, bad file mode, and hardlink (nlink > 1).
    let data3 = tempfile::tempdir().unwrap();
    let source = FakeSource::new(vec![(
        release.url(),
        FakeAction::Ok {
            bytes: archive.clone(),
            content_length: Some(archive.len() as u64),
        },
    )]);
    let part = install_from(data3.path(), &release, &source).unwrap();
    let exe = executable_for(data3.path(), &release).unwrap();

    // Non-executable mode refused.
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!installed_for(data3.path(), &release));
    assert!(executable_for(data3.path(), &release).is_err());

    // Group/world-writable file mode refused.
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(!installed_for(data3.path(), &release));
    assert!(executable_for(data3.path(), &release).is_err());
    assert!(remove_part_from(data3.path(), &part, &[release]).is_err());
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();

    // Hardlink (nlink > 1) refused.
    let hard = data3.path().join("hardlink-copy");
    fs::hard_link(&exe, &hard).unwrap();
    assert!(!installed_for(data3.path(), &release));
    assert!(executable_for(data3.path(), &release).is_err());
    assert!(remove_part_from(data3.path(), &part, &[release]).is_err());
    fs::remove_file(&hard).unwrap();

    // World-writable parent directory refused.
    let parent = data3.path().join("tools/sculta");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(!installed_for(data3.path(), &release));
    assert!(executable_for(data3.path(), &release).is_err());
    assert!(remove_part_from(data3.path(), &part, &[release]).is_err());
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();

    // Restoring safe permissions allows clean verification and removal.
    assert!(executable_for(data3.path(), &release).is_ok());
    remove_part_from(data3.path(), &part, &[release]).unwrap();
}
