#![forbid(unsafe_code)]

mod common;

use std::cell::RefCell;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;

use flate2::read::GzDecoder;
use tar::Archive as TarArchive;
use tempfile::TempDir;
use zip::ZipArchive;

use xtask::archive::{
    format_sha256_file, format_sha256sums, sha256_hex, unix_to_zip_datetime, write_tar_gz,
    write_zip, ArchiveEntry, MODE_EXECUTABLE, MODE_REGULAR,
};
use common::{fake_toolchain_reply, fixture_metadata, set_package_field};
use xtask::check::check_bundle;
use xtask::runner::{
    build_release_command, encoded_rustflags_for_remap, git_commit_timestamp, CommandOutput,
    CommandRunner, CommandSpec, FALLBACK_TIMESTAMP,
};
use xtask::scan::{scan_text_entries, HostPrivacyInfo};
use xtask::{
    bundle_filename, bundle_top_dir, check_workspace_versions, read_eva_version, run_dist,
    run_sizes, workspace_root,
};

struct FakeRunner {
    recorded: RefCell<Vec<CommandSpec>>,
    handler: Box<dyn Fn(&CommandSpec) -> Result<CommandOutput, String>>,
}

impl FakeRunner {
    fn new<F>(handler: F) -> Self
    where
        F: Fn(&CommandSpec) -> Result<CommandOutput, String> + 'static,
    {
        Self {
            recorded: RefCell::new(Vec::new()),
            handler: Box::new(handler),
        }
    }

    fn calls(&self) -> Vec<CommandSpec> {
        self.recorded.borrow().clone()
    }
}

impl CommandRunner for FakeRunner {
    fn run(&self, spec: &CommandSpec) -> Result<CommandOutput, String> {
        self.recorded.borrow_mut().push(spec.clone());
        (self.handler)(spec)
    }
}

fn sample_entries(top_dir: &str, exe_suffix: &str, include_licence: bool) -> Vec<ArchiveEntry> {
    let is_windows = !exe_suffix.is_empty();
    let mut entries = vec![
        ArchiveEntry {
            path: "VERSION".to_string(),
            data: b"0.1.0\n".to_vec(),
            executable: false,
        },
        ArchiveEntry {
            path: format!("bin/wb{exe_suffix}"),
            data: b"#!/bin/sh\necho wb\n".to_vec(),
            executable: true,
        },
        ArchiveEntry {
            path: "README.txt".to_string(),
            data: b"Eva test readme.\n".to_vec(),
            executable: false,
        },
        ArchiveEntry {
            path: format!("bin/eva{exe_suffix}"),
            data: b"#!/bin/sh\necho eva\n".to_vec(),
            executable: true,
        },
        ArchiveEntry {
            path: format!("bin/eva-d{exe_suffix}"),
            data: b"#!/bin/sh\necho eva-d\n".to_vec(),
            executable: true,
        },
        ArchiveEntry {
            path: format!("bin/eva-evals{exe_suffix}"),
            data: b"#!/bin/sh\necho eva-evals\n".to_vec(),
            executable: true,
        },
    ];
    if is_windows {
        entries.push(ArchiveEntry {
            path: format!("bin/eva-tray{exe_suffix}"),
            data: b"MZ fake eva-tray\n".to_vec(),
            executable: true,
        });
        entries.push(ArchiveEntry {
            path: "install.ps1".to_string(),
            data: b"# sample\n$Programs = @('eva.exe', 'eva-d.exe', 'eva-tray.exe', 'wb.exe', 'eva-evals.exe')\n"
                .to_vec(),
            executable: false,
        });
    } else {
        entries.push(ArchiveEntry {
            path: "install.sh".to_string(),
            data: b"#!/bin/sh\nPROGRAMS=\"eva eva-d wb eva-evals\"\n".to_vec(),
            executable: true,
        });
    }
    entries.push(ArchiveEntry {
        path: "THIRD-PARTY-NOTICES.txt".to_string(),
        data: b"Third-party notices for Eva\n".to_vec(),
        executable: false,
    });
    if include_licence {
        entries.push(ArchiveEntry {
            path: "LICENSE".to_string(),
            data: b"MIT License\n".to_vec(),
            executable: false,
        });
    }
    let sums = format_sha256sums(&entries);
    entries.push(ArchiveEntry {
        path: "SHA256SUMS".to_string(),
        data: sums.into_bytes(),
        executable: false,
    });
    for entry in &mut entries {
        entry.path = format!("{top_dir}/{}", entry.path);
    }
    entries
}

fn write_bundle_and_sha(dir: &Path, filename: &str, bytes: &[u8]) -> PathBuf {
    let bundle_path = dir.join(filename);
    let sha_path = dir.join(format!("{filename}.sha256"));
    fs::write(&bundle_path, bytes).expect("write bundle");
    let digest = sha256_hex(bytes);
    fs::write(&sha_path, format_sha256_file(&digest, filename)).expect("write sha256");
    bundle_path
}

#[test]
fn tar_gz_is_byte_identical_and_deterministic() {
    let top = "eva-0.1.0-linux-x86_64";
    let entries = sample_entries(top, "", false);
    let mut reversed = entries.clone();
    reversed.reverse();

    let mtime = 1_730_000_000;
    let first = write_tar_gz(&entries, mtime).expect("first tar.gz");
    let second = write_tar_gz(&entries, mtime).expect("second tar.gz");
    let from_reversed = write_tar_gz(&reversed, mtime).expect("reversed tar.gz");

    assert_eq!(first, second, "same input must produce identical bytes");
    assert_eq!(
        first, from_reversed,
        "entry order must not affect archive bytes"
    );

    // Inspect metadata inside the tar.gz.
    let mut archive = TarArchive::new(GzDecoder::new(Cursor::new(&first)));
    let mut paths = Vec::new();
    let prefix = format!("{top}/");
    for item in archive.entries().expect("tar entries") {
        let entry = item.expect("entry");
        let path = entry.path().expect("path").to_string_lossy().into_owned();
        let inner = path
            .strip_prefix(&prefix)
            .unwrap_or_else(|| panic!("expected entry `{path}` to start with `{prefix}`"));
        let header = entry.header();
        assert_eq!(header.uid().unwrap(), 0);
        assert_eq!(header.gid().unwrap(), 0);
        assert_eq!(header.username().unwrap().unwrap_or(""), "");
        assert_eq!(header.groupname().unwrap().unwrap_or(""), "");
        assert_eq!(header.mtime().unwrap(), mtime);
        let expected_mode = if inner.starts_with("bin/") || inner == "install.sh" {
            MODE_EXECUTABLE
        } else {
            MODE_REGULAR
        };
        assert_eq!(header.mode().unwrap() & 0o7777, expected_mode);
        paths.push(path);
    }

    assert_eq!(
        paths,
        vec![
            format!("{top}/README.txt"),
            format!("{top}/SHA256SUMS"),
            format!("{top}/THIRD-PARTY-NOTICES.txt"),
            format!("{top}/VERSION"),
            format!("{top}/bin/eva"),
            format!("{top}/bin/eva-d"),
            format!("{top}/bin/eva-evals"),
            format!("{top}/bin/wb"),
            format!("{top}/install.sh"),
        ]
    );
}

#[test]
fn zip_is_byte_identical_and_deterministic() {
    let top = "eva-0.1.0-windows-x86_64";
    let entries = sample_entries(top, ".exe", false);
    let mut reversed = entries.clone();
    reversed.reverse();

    let mtime = 1_730_000_000;
    let first = write_zip(&entries, mtime).expect("first zip");
    let second = write_zip(&entries, mtime).expect("second zip");
    let from_reversed = write_zip(&reversed, mtime).expect("reversed zip");

    assert_eq!(first, second, "same input must produce identical zip bytes");
    assert_eq!(
        first, from_reversed,
        "entry order must not affect zip bytes"
    );

    let mut archive = ZipArchive::new(Cursor::new(&first)).expect("open zip");
    let mut paths = Vec::new();
    let expected_dt = unix_to_zip_datetime(mtime);
    let prefix = format!("{top}/");
    for i in 0..archive.len() {
        let file = archive.by_index(i).expect("zip entry");
        let name = file.name().expect("entry name").to_string();
        let inner = name
            .strip_prefix(&prefix)
            .unwrap_or_else(|| panic!("expected zip entry `{name}` to start with `{prefix}`"));
        let expected_mode = if inner.starts_with("bin/") {
            MODE_EXECUTABLE
        } else {
            MODE_REGULAR
        };
        assert_eq!(file.unix_mode().unwrap() & 0o7777, expected_mode);
        assert_eq!(file.last_modified(), Some(expected_dt));
        paths.push(name);
    }

    assert_eq!(
        paths,
        vec![
            format!("{top}/README.txt"),
            format!("{top}/SHA256SUMS"),
            format!("{top}/THIRD-PARTY-NOTICES.txt"),
            format!("{top}/VERSION"),
            format!("{top}/bin/eva-d.exe"),
            format!("{top}/bin/eva-evals.exe"),
            format!("{top}/bin/eva-tray.exe"),
            format!("{top}/bin/eva.exe"),
            format!("{top}/bin/wb.exe"),
            format!("{top}/install.ps1"),
        ]
    );
}

#[test]
fn checker_accepts_valid_tar_gz_and_zip_bundles() {
    let tmp = TempDir::new().expect("tempdir");

    // .tar.gz without licence
    let tar_bytes = write_tar_gz(
        &sample_entries("eva-0.1.0-linux-x86_64", "", false),
        FALLBACK_TIMESTAMP,
    )
    .unwrap();
    let tar_path = write_bundle_and_sha(tmp.path(), "eva-0.1.0-linux-x86_64.tar.gz", &tar_bytes);
    check_bundle(&tar_path).expect("valid tar.gz should pass");

    // .tar.gz with LICENSE
    let tar_lic_bytes = write_tar_gz(
        &sample_entries("eva-0.1.0-macos-aarch64", "", true),
        FALLBACK_TIMESTAMP,
    )
    .unwrap();
    let tar_lic_path =
        write_bundle_and_sha(tmp.path(), "eva-0.1.0-macos-aarch64.tar.gz", &tar_lic_bytes);
    check_bundle(&tar_lic_path).expect("valid tar.gz with LICENSE should pass");

    // .zip with .exe binaries
    let zip_bytes = write_zip(
        &sample_entries("eva-0.1.0-windows-x86_64", ".exe", true),
        FALLBACK_TIMESTAMP,
    )
    .unwrap();
    let zip_path = write_bundle_and_sha(tmp.path(), "eva-0.1.0-windows-x86_64.zip", &zip_bytes);
    check_bundle(&zip_path).expect("valid zip should pass");
}

#[test]
fn checker_rejects_missing_or_bad_checksum() {
    let tmp = TempDir::new().expect("tempdir");
    let tar_bytes = write_tar_gz(
        &sample_entries("eva-0.1.0-linux-x86_64", "", false),
        FALLBACK_TIMESTAMP,
    )
    .unwrap();
    let bundle_path = tmp.path().join("eva-0.1.0-linux-x86_64.tar.gz");
    fs::write(&bundle_path, &tar_bytes).unwrap();

    // Missing .sha256
    let err = check_bundle(&bundle_path).unwrap_err();
    assert!(err.contains("Missing checksum file"), "unexpected err: {err}");

    // Bad checksum digest
    let sha_path = tmp.path().join("eva-0.1.0-linux-x86_64.tar.gz.sha256");
    fs::write(
        &sha_path,
        format!("{}  eva-0.1.0-linux-x86_64.tar.gz\n", "0".repeat(64)),
    )
    .unwrap();
    let err = check_bundle(&bundle_path).unwrap_err();
    assert!(err.contains("checksum mismatch"), "unexpected err: {err}");
}

#[test]
fn checker_rejects_missing_binary_non_executable_and_extra_files() {
    let tmp = TempDir::new().expect("tempdir");

    // Flat entry without top folder gets the older-version message
    let mut flat = sample_entries("flat-bundle", "", false);
    for e in &mut flat {
        e.path = e.path.strip_prefix("flat-bundle/").unwrap().to_string();
    }
    let bytes = write_tar_gz(&flat, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "flat-bundle.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert_eq!(
        err,
        "This archive was made by an older version and has no top folder."
    );
    // Missing bin/wb
    let mut missing_bin = sample_entries("missing-bin", "", false);
    missing_bin.retain(|e| e.path != "missing-bin/bin/wb");
    let bytes = write_tar_gz(&missing_bin, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "missing-bin.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(err.contains("bin/wb"), "unexpected err: {err}");

    // Non-executable binary
    let mut non_exec = sample_entries("non-exec", "", false);
    for e in &mut non_exec {
        if e.path == "non-exec/bin/eva" {
            e.executable = false;
        }
    }
    let bytes = write_tar_gz(&non_exec, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "non-exec.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(err.contains("not executable"), "unexpected err: {err}");

    // Missing README.txt
    let mut missing_readme = sample_entries("no-readme", "", false);
    missing_readme.retain(|e| e.path != "no-readme/README.txt");
    let bytes = write_tar_gz(&missing_readme, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "no-readme.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(err.contains("README.txt"), "unexpected err: {err}");

    // Extra unexpected file
    let mut extra = sample_entries("extra-file", "", false);
    extra.push(ArchiveEntry {
        path: "extra-file/notes.txt".to_string(),
        data: b"extra".to_vec(),
        executable: false,
    });
    let bytes = write_tar_gz(&extra, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "extra-file.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(err.contains("unexpected file `notes.txt`"), "unexpected err: {err}");
}

#[test]
fn privacy_scanner_catches_home_user_and_host() {
    let info = HostPrivacyInfo {
        home_paths: vec!["/home/alice-builder".to_string()],
        usernames: vec!["alice-builder".to_string()],
        hostnames: vec!["workstation-42".to_string()],
    };

    assert!(scan_text_entries([("README.txt", "Clean readme for Eva.\n")], &info).is_ok());

    let err = scan_text_entries(
        [("README.txt", "Built in /home/alice-builder/eva")],
        &info,
    )
    .unwrap_err();
    assert!(err.contains("home folder path"), "unexpected err: {err}");

    let err = scan_text_entries([("README.txt", "Contact ALICE-BUILDER")], &info).unwrap_err();
    assert!(err.contains("user name"), "unexpected err: {err}");

    let err = scan_text_entries([("VERSION", "0.1.0-workstation-42")], &info).unwrap_err();
    assert!(err.contains("host name"), "unexpected err: {err}");
}

#[test]
fn shipped_dist_notes_readme_is_clean() {
    let root = workspace_root().expect("workspace root");
    let readme = fs::read_to_string(root.join("dist-notes/README.txt")).expect("read README.txt");
    let install_sh =
        fs::read_to_string(root.join("dist-notes/install.sh")).expect("read install.sh");
    let install_ps1 =
        fs::read_to_string(root.join("dist-notes/install.ps1")).expect("read install.ps1");

    let first_five: Vec<&str> = readme.lines().take(5).collect();
    assert_eq!(first_five.len(), 5);
    let top_block = first_five.join("\n");
    assert!(top_block.contains("./install.sh"));
    assert!(top_block.contains(".\\install.ps1"));
    assert!(top_block.contains("eva setup"));

    assert!(readme.contains("bin/eva setup"));
    assert!(readme.contains("bin/eva open"));

    let version = read_eva_version(&root).expect("read eva version");
    assert!(!version.is_empty());

    let info = HostPrivacyInfo::collect(&xtask::runner::RealRunner, &root);
    scan_text_entries(
        [
            ("README.txt", readme.as_str()),
            ("VERSION", version.as_str()),
            ("install.sh", install_sh.as_str()),
            ("install.ps1", install_ps1.as_str()),
        ],
        &info,
    )
    .expect("dist-notes files must contain no private host info");
}

#[test]
fn windows_release_remaps_native_sources_without_changing_other_c_compilers() {
    for os in ["windows", "linux", "macos"] {
        let spec = xtask::runner::build_release_command_for_os(
            Path::new("demo-repo"), None, None, None, os,
        );
        let value = |name| spec.env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(value("AWS_LC_SYS_CC"), (os == "windows").then_some("clang.exe"));
        assert_eq!(value("CC"), None);
        assert!(value("CARGO_ENCODED_RUSTFLAGS").unwrap().contains("--remap-path-prefix="));
    }
}

#[test]
fn command_builders_produce_expected_cargo_and_git_invocations() {
    let ws = Path::new("/home/alice-builder/src/eva");
    let home = Path::new("/home/alice-builder");
    let cargo_home = Path::new("/opt/cargo");

    let spec = build_release_command(ws, Some(home), Some(cargo_home), Some("-C\x1ftarget-cpu=native"));
    assert_eq!(spec.program, "cargo");
    assert_eq!(
        spec.args,
        vec![
            "build", "--release", "--locked", "--bin", "eva", "--bin", "eva-d", "--bin", "wb",
            "--bin", "eva-evals",
        ]
    );
    assert_eq!(spec.cwd, ws);
    assert_eq!(spec.env.len(), 1);
    assert_eq!(spec.env[0].0, "CARGO_ENCODED_RUSTFLAGS");
    let expected_flags = if cfg!(target_os = "macos") {
        "-C\x1ftarget-cpu=native\x1f--remap-path-prefix=/home/alice-builder/src/eva=/src\x1f--remap-path-prefix=/opt/cargo=/cargo\x1f--remap-path-prefix=/home/alice-builder=/home/user\x1f-C\x1fdebuginfo=0\x1f-C\x1fstrip=symbols\x1f-C\x1fsplit-debuginfo=off"
    } else {
        "-C\x1ftarget-cpu=native\x1f--remap-path-prefix=/home/alice-builder/src/eva=/src\x1f--remap-path-prefix=/opt/cargo=/cargo\x1f--remap-path-prefix=/home/alice-builder=/home/user\x1f-C\x1fdebuginfo=0\x1f-C\x1fstrip=symbols"
    };
    assert_eq!(spec.env[0].1, expected_flags);

    // Git timestamp success
    let ok_runner = FakeRunner::new(|_| {
        Ok(CommandOutput {
            status_code: 0,
            stdout: "1733280000\n".to_string(),
            stderr: String::new(),
        })
    });
    assert_eq!(git_commit_timestamp(&ok_runner, ws), 1_733_280_000);
    let calls = ok_runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].program, "git");
    assert_eq!(calls[0].args, vec!["log", "-1", "--format=%ct"]);

    // Git timestamp fallback when not in git checkout
    let fail_runner = FakeRunner::new(|_| {
        Ok(CommandOutput {
            status_code: 128,
            stdout: String::new(),
            stderr: "not a git repository".to_string(),
        })
    });
    assert_eq!(git_commit_timestamp(&fail_runner, ws), FALLBACK_TIMESTAMP);
}

#[test]
fn run_dist_and_run_sizes_with_fake_runner() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path();
    fs::create_dir_all(ws.join("crates/eva-cli")).unwrap();
    fs::write(
        ws.join("crates/eva-cli/Cargo.toml"),
        "[package]\nname = \"eva-cli\"\nversion = \"1.2.3\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(ws.join("dist-notes")).unwrap();
    fs::write(
        ws.join("dist-notes/README.txt"),
        "Eva is a local assistant. Run bin/eva setup then bin/eva open.\n",
    )
    .unwrap();
    let real_root = workspace_root().expect("workspace root");
    fs::copy(
        real_root.join("dist-notes/install.sh"),
        ws.join("dist-notes/install.sh"),
    )
    .unwrap();
    fs::copy(
        real_root.join("dist-notes/install.ps1"),
        ws.join("dist-notes/install.ps1"),
    )
    .unwrap();

    let metadata = fixture_metadata(&ws.join("deps")).to_string();
    let ws_clone = ws.to_path_buf();
    let runner = FakeRunner::new(move |spec| {
        if let Some(reply) = fake_toolchain_reply(spec, &metadata) {
            return Ok(reply);
        }
        if spec.program == "cargo" {
            let rel = ws_clone.join("target/release");
            fs::create_dir_all(&rel).unwrap();
            fs::write(rel.join("eva"), vec![0x7f; 1024]).unwrap();
            fs::write(rel.join("eva-d"), vec![0x7f; 2048]).unwrap();
            fs::write(rel.join("wb"), vec![0x7f; 512]).unwrap();
            fs::write(rel.join("eva-evals"), vec![0x7f; 256]).unwrap();
            // One is counted on a Mac only, the other on Windows only.
            fs::write(rel.join("eva-ears"), b"").unwrap();
            fs::write(rel.join("eva-tray"), b"").unwrap();
            Ok(CommandOutput {
                status_code: 0,
                stdout: String::new(),
                stderr: String::new(),
            })
        } else if spec.program == "git" {
            Ok(CommandOutput {
                status_code: 0,
                stdout: "1733280000\n".to_string(),
                stderr: String::new(),
            })
        } else {
            Err(format!("unexpected program: {}", spec.program))
        }
    });

    let privacy = HostPrivacyInfo {
        home_paths: vec!["/home/fakeuser".to_string()],
        usernames: vec!["fakeuser".to_string()],
        hostnames: vec!["fakehost".to_string()],
    };

    let res = run_dist(ws, &runner, "linux", "x86_64", &privacy).expect("run_dist");
    assert_eq!(
        res.bundle_path.file_name().unwrap().to_str().unwrap(),
        bundle_filename("1.2.3", "linux", "x86_64")
    );
    assert!(res.bundle_path.is_file());
    assert!(res.sha256_path.is_file());
    check_bundle(&res.bundle_path).expect("built bundle must pass --check");

    let calls = runner.calls();
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[0].program, "rustc");
    assert_eq!(calls[1].program, "cargo");
    assert_eq!(calls[1].args[0], "metadata");
    assert_eq!(calls[2].program, "cargo");
    assert_eq!(calls[2].args[0], "tree");
    assert_eq!(calls[3].program, "cargo");
    assert_eq!(calls[3].args[0], "build");
    assert_eq!(calls[4].program, "git");

    // sizes should not invoke cargo again since binaries already exist
    let report = run_sizes(ws, &runner, "").expect("run_sizes");
    assert!(report.contains("eva"));
    assert!(report.contains("eva-d"));
    assert!(report.contains("wb"));
    assert!(report.contains("eva-evals"));
    assert!(report.contains("3840 bytes"));
    assert_eq!(runner.calls().len(), 5, "sizes should reuse existing binaries");
}

#[test]
fn remap_path_prefix_strips_home_path_from_compiled_binary() {
    let tmp = TempDir::new().expect("tempdir");
    // Use a distinctive fake home folder name so we can reliably scan the compiled binary.
    let fake_home = tmp.path().join("secret-home-folder-9f3a");
    let crate_dir = fake_home.join("sample-crate");
    fs::create_dir_all(crate_dir.join("src")).unwrap();

    fs::write(
        crate_dir.join("Cargo.toml"),
        "[package]\nname = \"sample-crate\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        crate_dir.join("src/main.rs"),
        "fn main() {\n    let p = concat!(file!(), \":\", line!());\n    if std::env::args().len() > 100 {\n        panic!(\"at {}\", p);\n    }\n    println!(\"{}\", p);\n}\n",
    )
    .unwrap();

    let encoded_flags = encoded_rustflags_for_remap(None, Some(&fake_home), &crate_dir, None);

    let status = Command::new("cargo")
        .arg("build")
        .current_dir(&crate_dir)
        .env("CARGO_ENCODED_RUSTFLAGS", &encoded_flags)
        // The binary is read from the sample crate's own target folder below, so a shared
        // target folder set by the person running the tests must not apply here.
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .output()
        .expect("run cargo build on sample crate");

    assert!(
        status.status.success(),
        "sample crate build failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );

    let bin_name = format!("sample-crate{}", std::env::consts::EXE_SUFFIX);
    let bin_path = crate_dir.join("target/debug").join(bin_name);
    let bin_bytes = fs::read(&bin_path).expect("read compiled sample binary");
    assert!(!bin_bytes.is_empty());

    let mut forbidden: Vec<String> = vec![
        fake_home.to_string_lossy().into_owned(),
        "secret-home-folder-9f3a".to_string(),
    ];
    if let Ok(canon) = fs::canonicalize(&fake_home) {
        let canon_str = canon.to_string_lossy().into_owned();
        if !forbidden.contains(&canon_str) {
            forbidden.push(canon_str);
        }
    }

    for needle in &forbidden {
        let needle_bytes = needle.as_bytes();
        let found = bin_bytes
            .windows(needle_bytes.len())
            .any(|w| w == needle_bytes);
        assert!(
            !found,
            "compiled binary still contains remapped fake home path `{needle}`"
        );
    }
}

#[cfg(unix)]
#[test]
fn encoded_rustflags_covers_both_symlink_and_canonical_spellings() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().expect("tempdir");
    let real_home = tmp.path().join("real-home");
    let link_home = tmp.path().join("link-home");
    fs::create_dir_all(real_home.join("ws")).unwrap();
    symlink(&real_home, &link_home).expect("create symlink");

    let link_ws = link_home.join("ws");
    let flags = encoded_rustflags_for_remap(None, Some(&link_home), &link_ws, None);
    let parts: Vec<&str> = flags.split('\x1f').collect();

    let canon_home = fs::canonicalize(&link_home).unwrap();
    let canon_ws = fs::canonicalize(&link_ws).unwrap();

    assert!(parts.contains(&format!("--remap-path-prefix={}=/src", link_ws.display()).as_str()));
    assert!(parts.contains(&format!("--remap-path-prefix={}=/src", canon_ws.display()).as_str()));
    assert!(
        parts.contains(&format!("--remap-path-prefix={}=/home/user", link_home.display()).as_str())
    );
    assert!(parts.contains(
        &format!("--remap-path-prefix={}=/home/user", canon_home.display()).as_str()
    ));
}

#[test]
fn run_dist_refuses_binary_containing_home_path() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path();
    fs::create_dir_all(ws.join("crates/eva-cli")).unwrap();
    fs::write(
        ws.join("crates/eva-cli/Cargo.toml"),
        "[package]\nname = \"eva-cli\"\nversion = \"1.2.3\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(ws.join("dist-notes")).unwrap();
    fs::write(
        ws.join("dist-notes/README.txt"),
        "Eva is a local assistant. Run bin/eva setup then bin/eva open.\n",
    )
    .unwrap();
    let real_root = workspace_root().expect("workspace root");
    fs::copy(
        real_root.join("dist-notes/install.sh"),
        ws.join("dist-notes/install.sh"),
    )
    .unwrap();
    fs::copy(
        real_root.join("dist-notes/install.ps1"),
        ws.join("dist-notes/install.ps1"),
    )
    .unwrap();

    let metadata = fixture_metadata(&ws.join("deps")).to_string();
    let ws_clone = ws.to_path_buf();
    let runner = FakeRunner::new(move |spec| {
        if let Some(reply) = fake_toolchain_reply(spec, &metadata) {
            return Ok(reply);
        }
        if spec.program == "cargo" {
            let rel = ws_clone.join("target/release");
            fs::create_dir_all(&rel).unwrap();
            fs::write(rel.join("eva"), b"\x7fELF clean binary").unwrap();
            fs::write(
                rel.join("eva-d"),
                b"\x7fELF leaked /private/var/folders/builder-home/src",
            )
            .unwrap();
            fs::write(rel.join("wb"), b"\x7fELF clean binary").unwrap();
            fs::write(rel.join("eva-evals"), b"\x7fELF clean binary").unwrap();
            fs::write(rel.join("eva-ears"), b"\x7fELF clean binary").unwrap();
            Ok(CommandOutput {
                status_code: 0,
                stdout: String::new(),
                stderr: String::new(),
            })
        } else {
            Ok(CommandOutput {
                status_code: 0,
                stdout: "1733280000\n".to_string(),
                stderr: String::new(),
            })
        }
    });

    let privacy = HostPrivacyInfo {
        home_paths: vec![
            "/var/folders/builder-home".to_string(),
            "/private/var/folders/builder-home".to_string(),
        ],
        usernames: vec!["builder".to_string()],
        hostnames: vec!["buildbox".to_string()],
    };

    let err = run_dist(ws, &runner, "macos", "aarch64", &privacy).unwrap_err();
    assert!(err.contains("bin/eva-d"), "unexpected err: {err}");
    assert!(err.contains("home folder path"), "unexpected err: {err}");
    assert!(
        !ws.join("target/dist").exists(),
        "must not write a bundle when a binary leaks the home path"
    );
}

fn extract_markdown_link_targets(markdown: &str) -> Vec<(usize, String)> {
    let mut results = Vec::new();
    let mut in_fence = false;

    for (idx, line) in markdown.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }

        let bytes = line.as_bytes();
        let mut i = 0;
        let mut in_inline_code = false;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                in_inline_code = !in_inline_code;
                i += 1;
                continue;
            }
            if !in_inline_code && bytes[i] == b']' && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
                // Find the matching closing ')'
                let start = i + 2;
                let mut depth = 1usize;
                let mut j = start;
                while j < bytes.len() && depth > 0 {
                    match bytes[j] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    if depth > 0 {
                        j += 1;
                    }
                }
                if depth == 0 {
                    let raw = line[start..j].trim();
                    let target = raw
                        .trim_start_matches('<')
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim_end_matches('>');
                    if !target.is_empty() {
                        results.push((idx + 1, target.to_string()));
                    }
                    i = j + 1;
                    continue;
                }
            }
            i += 1;
        }
    }

    results
}

#[test]
fn docs_relative_links_and_images_resolve() {
    let root = workspace_root().expect("workspace root");
    let mut md_files = vec![root.join("README.md")];
    let docs_dir = root.join("docs");
    for entry in fs::read_dir(&docs_dir).expect("read docs/") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) == Some("md") {
            md_files.push(path);
        }
    }
    md_files.sort();
    assert!(
        md_files.len() >= 10,
        "expected README.md and docs/*.md files, found {}",
        md_files.len()
    );

    let mut checked_links = 0usize;
    let mut broken = Vec::new();

    for md_path in &md_files {
        let content = fs::read_to_string(md_path)
            .unwrap_or_else(|e| panic!("failed to read `{}`: {e}", md_path.display()));
        let base_dir = md_path.parent().expect("markdown parent dir");
        for (line_no, target) in extract_markdown_link_targets(&content) {
            if target.starts_with("http://")
                || target.starts_with("https://")
                || target.starts_with("mailto:")
                || target.starts_with('#')
            {
                continue;
            }
            let file_part = target.split('#').next().unwrap_or("");
            if file_part.is_empty() {
                continue;
            }
            checked_links += 1;
            let resolved = base_dir.join(file_part);
            if !resolved.is_file() {
                broken.push(format!(
                    "{}:{line_no} -> `{target}` (resolved to `{}`)",
                    md_path.display(),
                    resolved.display()
                ));
            }
        }
    }

    assert!(
        checked_links > 0,
        "expected to check at least one relative link in README.md and docs/"
    );
    assert!(
        broken.is_empty(),
        "broken relative links or image references found:\n{}",
        broken.join("\n")
    );
}

fn rebuild_sha256sums(top_dir: &str, entries: &mut Vec<ArchiveEntry>) {
    let prefix = format!("{top_dir}/");
    let sums_path = format!("{prefix}SHA256SUMS");
    entries.retain(|e| e.path != sums_path);
    let inner_entries: Vec<ArchiveEntry> = entries
        .iter()
        .map(|e| ArchiveEntry {
            path: e
                .path
                .strip_prefix(&prefix)
                .unwrap_or(&e.path)
                .to_string(),
            data: e.data.clone(),
            executable: e.executable,
        })
        .collect();
    let sums = format_sha256sums(&inner_entries);
    entries.push(ArchiveEntry {
        path: sums_path,
        data: sums.into_bytes(),
        executable: false,
    });
}

#[test]
fn checker_validates_install_scripts_and_in_bundle_checksums() {
    let tmp = TempDir::new().expect("tempdir");

    // Missing install.sh in .tar.gz
    let mut missing_sh = sample_entries("no-sh", "", false);
    missing_sh.retain(|e| e.path != "no-sh/install.sh");
    rebuild_sha256sums("no-sh", &mut missing_sh);
    let bytes = write_tar_gz(&missing_sh, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "no-sh.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(err.contains("install.sh"), "unexpected err: {err}");

    // Wrong-platform script in .tar.gz
    let mut wrong_sh = sample_entries("wrong-sh", "", false);
    wrong_sh.push(ArchiveEntry {
        path: "wrong-sh/install.ps1".to_string(),
        data: b"$Programs = @('eva.exe', 'eva-d.exe', 'wb.exe', 'eva-evals.exe')\n".to_vec(),
        executable: false,
    });
    rebuild_sha256sums("wrong-sh", &mut wrong_sh);
    let bytes = write_tar_gz(&wrong_sh, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "wrong-sh.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(err.contains("install.ps1"), "unexpected err: {err}");

    // Wrong-platform script in .zip
    let mut wrong_zip = sample_entries("wrong-zip", ".exe", false);
    wrong_zip.push(ArchiveEntry {
        path: "wrong-zip/install.sh".to_string(),
        data: b"#!/bin/sh\nPROGRAMS=\"eva eva-d wb eva-evals\"\n".to_vec(),
        executable: true,
    });
    rebuild_sha256sums("wrong-zip", &mut wrong_zip);
    let bytes = write_zip(&wrong_zip, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "wrong-zip.zip", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(err.contains("install.sh"), "unexpected err: {err}");

    // Non-executable install.sh in .tar.gz
    let mut non_exec_sh = sample_entries("non-exec-sh", "", false);
    for e in &mut non_exec_sh {
        if e.path == "non-exec-sh/install.sh" {
            e.executable = false;
        }
    }
    rebuild_sha256sums("non-exec-sh", &mut non_exec_sh);
    let bytes = write_tar_gz(&non_exec_sh, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "non-exec-sh.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(
        err.contains("install.sh") && err.contains("not executable"),
        "unexpected err: {err}"
    );

    // Program list mismatch in install.sh
    let mut bad_progs_sh = sample_entries("bad-progs", "", false);
    for e in &mut bad_progs_sh {
        if e.path == "bad-progs/install.sh" {
            e.data = b"#!/bin/sh\nPROGRAMS=\"eva eva-d\"\n".to_vec();
        }
    }
    rebuild_sha256sums("bad-progs", &mut bad_progs_sh);
    let bytes = write_tar_gz(&bad_progs_sh, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "bad-progs.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(err.contains("lists programs"), "unexpected err: {err}");

    // Program list mismatch in install.ps1
    let mut bad_progs_ps1 = sample_entries("bad-progs", ".exe", false);
    for e in &mut bad_progs_ps1 {
        if e.path == "bad-progs/install.ps1" {
            e.data = b"$Programs = @('eva.exe', 'other.exe', 'wb.exe')\n".to_vec();
        }
    }
    rebuild_sha256sums("bad-progs", &mut bad_progs_ps1);
    let bytes = write_zip(&bad_progs_ps1, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "bad-progs.zip", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(err.contains("lists programs"), "unexpected err: {err}");

    // Missing SHA256SUMS
    let mut no_sums = sample_entries("no-sums", "", false);
    no_sums.retain(|e| e.path != "no-sums/SHA256SUMS");
    let bytes = write_tar_gz(&no_sums, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "no-sums.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(err.contains("SHA256SUMS"), "unexpected err: {err}");

    // SHA256SUMS omits install.sh
    let mut omit_script = sample_entries("omit-script", "", false);
    for e in &mut omit_script {
        if e.path == "omit-script/SHA256SUMS" {
            let text = String::from_utf8(e.data.clone()).unwrap();
            let filtered: String = text
                .lines()
                .filter(|l| !l.ends_with("  install.sh"))
                .map(|l| format!("{l}\n"))
                .collect();
            e.data = filtered.into_bytes();
        }
    }
    let bytes = write_tar_gz(&omit_script, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "omit-script.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(
        err.contains("SHA256SUMS does not cover install script"),
        "unexpected err: {err}"
    );

    // SHA256SUMS digest mismatch for a binary
    let mut bad_sum = sample_entries("bad-sum", "", false);
    for e in &mut bad_sum {
        if e.path == "bad-sum/bin/eva" {
            e.data = b"#!/bin/sh\necho tampered\n".to_vec();
        }
    }
    let bytes = write_tar_gz(&bad_sum, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "bad-sum.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert!(
        err.contains("SHA256SUMS mismatch for `bin/eva`"),
        "unexpected err: {err}"
    );
}

#[test]
fn run_dist_windows_zip_includes_ps1_and_passes_check() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path();
    fs::create_dir_all(ws.join("crates/eva-cli")).unwrap();
    fs::write(
        ws.join("crates/eva-cli/Cargo.toml"),
        "[package]\nname = \"eva-cli\"\nversion = \"1.2.3\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(ws.join("dist-notes")).unwrap();
    let real_root = workspace_root().expect("workspace root");
    fs::copy(
        real_root.join("dist-notes/README.txt"),
        ws.join("dist-notes/README.txt"),
    )
    .unwrap();
    fs::copy(
        real_root.join("dist-notes/install.ps1"),
        ws.join("dist-notes/install.ps1"),
    )
    .unwrap();

    let metadata = fixture_metadata(&ws.join("deps")).to_string();
    let ws_clone = ws.to_path_buf();
    let runner = FakeRunner::new(move |spec| {
        if let Some(reply) = fake_toolchain_reply(spec, &metadata) {
            return Ok(reply);
        }
        if spec.program == "cargo" {
            let rel = ws_clone.join("target/release");
            fs::create_dir_all(&rel).unwrap();
            fs::write(rel.join("eva.exe"), b"MZ fake eva").unwrap();
            fs::write(rel.join("eva-d.exe"), b"MZ fake eva-d").unwrap();
            fs::write(rel.join("eva-tray.exe"), b"MZ fake eva-tray").unwrap();
            fs::write(rel.join("wb.exe"), b"MZ fake wb").unwrap();
            fs::write(rel.join("eva-evals.exe"), b"MZ fake eva-evals").unwrap();
        }
        Ok(CommandOutput {
            status_code: 0,
            stdout: "1733280000\n".to_string(),
            stderr: String::new(),
        })
    });

    let privacy = HostPrivacyInfo {
        home_paths: vec!["/home/fakeuser".to_string()],
        usernames: vec!["fakeuser".to_string()],
        hostnames: vec!["fakehost".to_string()],
    };

    let res = run_dist(ws, &runner, "windows", "x86_64", &privacy).expect("run_dist windows");
    assert_eq!(
        res.bundle_path.file_name().unwrap().to_str().unwrap(),
        bundle_filename("1.2.3", "windows", "x86_64")
    );
    check_bundle(&res.bundle_path).expect("windows zip bundle must pass --check");
}

#[cfg(unix)]
fn build_synthetic_unpacked_bundle(dir: &Path, version_tag: &str) {
    use std::os::unix::fs::PermissionsExt;

    let root = workspace_root().expect("workspace root");
    let install_sh_bytes = fs::read(root.join("dist-notes/install.sh")).expect("read install.sh");

    fs::create_dir_all(dir.join("bin")).unwrap();
    let mut entries = Vec::new();
    for prog in ["eva", "eva-d", "wb", "eva-evals"] {
        let data = format!("#!/bin/sh\necho {prog}-{version_tag}\n").into_bytes();
        let p = dir.join("bin").join(prog);
        fs::write(&p, &data).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        entries.push(ArchiveEntry {
            path: format!("bin/{prog}"),
            data,
            executable: true,
        });
    }

    let install_path = dir.join("install.sh");
    fs::write(&install_path, &install_sh_bytes).unwrap();
    fs::set_permissions(&install_path, fs::Permissions::from_mode(0o755)).unwrap();
    entries.push(ArchiveEntry {
        path: "install.sh".to_string(),
        data: install_sh_bytes,
        executable: true,
    });
    fs::write(dir.join("VERSION"), format!("{version_tag}\n")).unwrap();


    let sums = format_sha256sums(&entries);
    fs::write(dir.join("SHA256SUMS"), sums).unwrap();
}

#[cfg(unix)]
#[test]
fn install_sh_passes_sh_syntax_and_optional_shellcheck() {
    let root = workspace_root().expect("workspace root");
    let script = root.join("dist-notes/install.sh");

    let out = Command::new("sh")
        .arg("-n")
        .arg(&script)
        .output()
        .expect("run sh -n");
    assert!(
        out.status.success(),
        "sh -n failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    if let Ok(sc) = Command::new("shellcheck").arg(&script).output() {
        assert!(
            sc.status.success(),
            "shellcheck failed:\n{}\n{}",
            String::from_utf8_lossy(&sc.stdout),
            String::from_utf8_lossy(&sc.stderr)
        );
    }
}

#[cfg(unix)]
#[test]
fn install_sh_scenarios_in_temporary_home() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();

    let bundle_v1 = tmp.path().join("bundle-v1");
    build_synthetic_unpacked_bundle(&bundle_v1, "v1");

    let base_path = "/usr/bin:/bin";

    // 1. --dry-run changes nothing and prints steps + PATH hint + eva setup
    let dry = Command::new("sh")
        .arg(bundle_v1.join("install.sh"))
        .arg("--dry-run")
        .current_dir(&bundle_v1)
        .env("HOME", &home)
        .env("PATH", base_path)
        .env("SHELL", "/bin/zsh")
        .output()
        .expect("run install.sh --dry-run");
    assert!(
        dry.status.success(),
        "dry-run failed: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_out = String::from_utf8_lossy(&dry.stdout);
    assert!(dry_out.contains("[dry-run]"), "stdout: {dry_out}");
    assert!(dry_out.contains("is not on your PATH"), "stdout: {dry_out}");
    assert!(dry_out.contains("~/.zshrc"), "stdout: {dry_out}");
    // The shell does not find `eva` before that line is added, so the next command has the whole path.
    assert!(dry_out.contains(&format!("run: {}/.local/bin/eva setup", home.display())), "stdout: {dry_out}");
    assert!(
        !home.join(".local/bin").exists(),
        "--dry-run must not create ~/.local/bin"
    );

    // 2. Refusal as root via EVA_INSTALL_TEST_UID=0
    let root_out = Command::new("sh")
        .arg(bundle_v1.join("install.sh"))
        .current_dir(&bundle_v1)
        .env("HOME", &home)
        .env("PATH", base_path)
        .env("EVA_INSTALL_TEST_UID", "0")
        .output()
        .expect("run install.sh as simulated root");
    assert!(!root_out.status.success(), "must refuse root");
    let root_err = String::from_utf8_lossy(&root_out.stderr);
    assert!(
        root_err.contains("do not run this installer as root"),
        "stderr: {root_err}"
    );
    assert!(!home.join(".local/bin").exists());

    // 3. Fresh install into default ~/.local/bin (PATH missing it)
    let fresh = Command::new("sh")
        .arg(bundle_v1.join("install.sh"))
        .current_dir(&bundle_v1)
        .env("HOME", &home)
        .env("PATH", base_path)
        .env("SHELL", "/bin/bash")
        .output()
        .expect("run fresh install.sh");
    assert!(
        fresh.status.success(),
        "fresh install failed: {}",
        String::from_utf8_lossy(&fresh.stderr)
    );
    let fresh_out = String::from_utf8_lossy(&fresh.stdout);
    assert!(fresh_out.contains("Checksums OK."), "stdout: {fresh_out}");
    assert!(fresh_out.contains("~/.bashrc"), "stdout: {fresh_out}");
    assert!(fresh_out.contains("eva setup"), "stdout: {fresh_out}");

    let bin_dir = home.join(".local/bin");
    for prog in ["eva", "eva-d", "wb", "eva-evals"] {
        let p = bin_dir.join(prog);
        assert!(p.is_file(), "expected {prog} installed");
        let mode = fs::metadata(&p).unwrap().permissions().mode();
        assert_ne!(mode & 0o111, 0, "{prog} must be executable");
        assert!(fs::read_to_string(&p).unwrap().contains("v1"));
        assert!(!bin_dir.join(format!("{prog}.previous")).exists());
    }
    assert!(bin_dir.join(".eva-installed-files").is_file());
    let meta_path = bin_dir.join(".eva-install-meta");
    assert!(meta_path.is_file(), "expected .eva-install-meta");
    let meta_v1 = fs::read_to_string(&meta_path).unwrap();
    assert!(meta_v1.contains(&format!("bin_dir={}", bin_dir.display())));
    assert!(meta_v1.contains("installed_at="));
    assert!(meta_v1.contains("version=v1"));
    assert!(
        !home.join(".eva").exists(),
        "installer must not touch Eva's data folder"
    );

    // Put an unrelated user file in ~/.local/bin to verify uninstall leaves it alone.
    fs::write(bin_dir.join("my-other-tool"), "keep me\n").unwrap();

    // 4. Upgrade install over v1 with v2 -> creates .previous backups and recognizes PATH
    let bundle_v2 = tmp.path().join("bundle-v2");
    build_synthetic_unpacked_bundle(&bundle_v2, "v2");
    let path_with_bin = format!("{}:{base_path}", bin_dir.display());
    let upgrade = Command::new("sh")
        .arg(bundle_v2.join("install.sh"))
        .current_dir(&bundle_v2)
        .env("HOME", &home)
        .env("PATH", &path_with_bin)
        .output()
        .expect("run upgrade install.sh");
    assert!(
        upgrade.status.success(),
        "upgrade failed: {}",
        String::from_utf8_lossy(&upgrade.stderr)
    );
    let upgrade_out = String::from_utf8_lossy(&upgrade.stdout);
    assert!(
        upgrade_out.contains("is already on your PATH"),
        "stdout: {upgrade_out}"
    );
    for prog in ["eva", "eva-d", "wb", "eva-evals"] {
        assert!(fs::read_to_string(bin_dir.join(prog)).unwrap().contains("v2"));
        let prev = bin_dir.join(format!("{prog}.previous"));
        assert!(prev.is_file(), "expected {prog}.previous backup");
        assert!(fs::read_to_string(&prev).unwrap().contains("v1"));
    }
    let meta_v2 = fs::read_to_string(&meta_path).unwrap();
    assert!(meta_v2.contains("version=v2"));

    // 5. Checksum mismatch stops without modifying target folder
    let bad_bundle = tmp.path().join("bundle-bad");
    build_synthetic_unpacked_bundle(&bad_bundle, "v3");
    fs::write(bad_bundle.join("bin/eva"), "#!/bin/sh\necho tampered\n").unwrap();
    let custom_dir = tmp.path().join("custom-bin");
    let mismatch = Command::new("sh")
        .arg(bad_bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&custom_dir)
        .current_dir(&bad_bundle)
        .env("HOME", &home)
        .env("PATH", base_path)
        .output()
        .expect("run checksum mismatch");
    assert!(!mismatch.status.success(), "must fail on checksum mismatch");
    let mismatch_err = String::from_utf8_lossy(&mismatch.stderr);
    assert!(
        mismatch_err.contains("checksum mismatch"),
        "stderr: {mismatch_err}"
    );
    assert!(
        !custom_dir.exists(),
        "must not create target dir or copy files on checksum mismatch"
    );

    // 6. --uninstall removes only installed files and manifest, preserves .previous and unrelated files
    let uninstall = Command::new("sh")
        .arg(bundle_v2.join("install.sh"))
        .arg("--uninstall")
        .current_dir(&bundle_v2)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("PATH", base_path)
        .output()
        .expect("run install.sh --uninstall");
    assert!(
        uninstall.status.success(),
        "uninstall failed: {}",
        String::from_utf8_lossy(&uninstall.stderr)
    );
    let uninstall_out = String::from_utf8_lossy(&uninstall.stdout);
    assert!(
        !uninstall_out.contains("eva setup remove"),
        "must not point to eva setup remove when no data/unit exists: {uninstall_out}"
    );
    for prog in ["eva", "eva-d", "wb", "eva-evals"] {
        assert!(!bin_dir.join(prog).exists(), "{prog} should be removed");
        assert!(
            bin_dir.join(format!("{prog}.previous")).is_file(),
            "{prog}.previous must not be removed or restored"
        );
    }
    assert!(!bin_dir.join(".eva-installed-files").exists());
    assert!(!bin_dir.join(".eva-install-meta").exists());
    assert!(
        bin_dir.join("my-other-tool").is_file(),
        "unrelated file must not be removed"
    );
}

#[test]
fn install_ps1_static_checks() {
    let root = workspace_root().expect("workspace root");
    let content =
        fs::read_to_string(root.join("dist-notes/install.ps1")).expect("read install.ps1");

    // Top 3-sentence comment block
    let top_comments: Vec<&str> = content
        .lines()
        .take(3)
        .filter(|l| l.starts_with('#'))
        .collect();
    assert_eq!(
        top_comments.len(),
        3,
        "install.ps1 must start with a 3-line/3-sentence comment"
    );

    // Names exact Windows programs and required features
    for required in [
        "eva.exe",
        "eva-d.exe",
        "eva-tray.exe",
        "wb.exe",
        "eva-evals.exe",
        "LOCALAPPDATA",
        "Programs\\Eva",
        "-DryRun",
        "-Uninstall",
        "-Yes",
        "SHA256SUMS",
        ".previous",
        "'User'",
        "eva setup",
        "eva setup remove",
        "Remove-Item",
        "EVA_INSTALL_TEST_UNIT_PATH",
        // The current shell may resolve a bare eva to an older installation.
        "GetUnresolvedProviderPathFromPSPath($BinDir)",
        "EscapeSingleQuotedStringContent($BinDir)",
        r"& '$escapedBinDir\eva.exe' setup",
        "'$escapedBinDir;' + [Environment]::GetEnvironmentVariable",
    ] {
        assert!(
            content.contains(required),
            "install.ps1 is missing expected reference `{required}`"
        );
    }

    // Never mentions machine-wide PATH, administrator rights, or downloads
    for forbidden in [
        "'Machine'",
        "\"Machine\"",
        "HKLM",
        "HKEY_LOCAL_MACHINE",
        "Administrator",
        "RunAsAdministrator",
        "RunAs",
        "Invoke-WebRequest",
        "Invoke-RestMethod",
    ] {
        assert!(
            !content.contains(forbidden),
            "install.ps1 must not contain `{forbidden}`"
        );
    }
}

#[test]
fn run_dist_entries_all_start_with_top_folder_for_both_archive_kinds() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path();
    fs::create_dir_all(ws.join("crates/eva-cli")).unwrap();
    fs::write(
        ws.join("crates/eva-cli/Cargo.toml"),
        "[package]\nname = \"eva-cli\"\nversion = \"2.3.4\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(ws.join("dist-notes")).unwrap();
    let real_root = workspace_root().expect("workspace root");
    for name in ["README.txt", "install.sh", "install.ps1"] {
        fs::copy(
            real_root.join("dist-notes").join(name),
            ws.join("dist-notes").join(name),
        )
        .unwrap();
    }

    let metadata = fixture_metadata(&ws.join("deps")).to_string();
    let ws_clone = ws.to_path_buf();
    let runner = FakeRunner::new(move |spec| {
        if let Some(reply) = fake_toolchain_reply(spec, &metadata) {
            return Ok(reply);
        }
        if spec.program == "cargo" {
            let rel = ws_clone.join("target/release");
            fs::create_dir_all(&rel).unwrap();
            for bin in ["eva", "eva-d", "wb", "eva-evals"] {
                fs::write(rel.join(bin), format!("#!/bin/sh\necho {bin}\n")).unwrap();
                fs::write(rel.join(format!("{bin}.exe")), format!("MZ {bin}")).unwrap();
            }
            fs::write(rel.join("eva-tray.exe"), "MZ eva-tray").unwrap();
            fs::write(rel.join("eva-ears"), "#!/bin/sh\necho eva-ears\n").unwrap();
        }
        Ok(CommandOutput {
            status_code: 0,
            stdout: "1733280000\n".to_string(),
            stderr: String::new(),
        })
    });
    let privacy = HostPrivacyInfo {
        home_paths: vec!["/home/fakeuser".to_string()],
        usernames: vec!["fakeuser".to_string()],
        hostnames: vec!["fakehost".to_string()],
    };

    // .tar.gz
    let tar_res = run_dist(ws, &runner, "linux", "x86_64", &privacy).expect("linux dist");
    let tar_top = format!("{}/", bundle_top_dir("2.3.4", "linux", "x86_64"));
    let tar_bytes = fs::read(&tar_res.bundle_path).unwrap();
    let mut tar_archive = TarArchive::new(GzDecoder::new(Cursor::new(&tar_bytes)));
    let mut tar_count = 0usize;
    let mut tar_paths = Vec::new();
    let mut sums_text = String::new();
    for item in tar_archive.entries().unwrap() {
        let mut entry = item.unwrap();
        let p = entry.path().unwrap().to_string_lossy().into_owned();
        assert!(p.starts_with(&tar_top), "tar entry `{p}` missing prefix `{tar_top}`");
        if p == format!("{tar_top}SHA256SUMS") {
            use std::io::Read;
            entry.read_to_string(&mut sums_text).unwrap();
        }
        tar_paths.push(p);
        tar_count += 1;
    }
    assert!(tar_count >= 8);
    for bin in ["eva", "eva-d", "wb", "eva-evals"] {
        assert!(
            tar_paths.contains(&format!("{tar_top}bin/{bin}")),
            "missing bin/{bin} in tar listing"
        );
        assert!(
            sums_text.contains(&format!("  bin/{bin}\n")),
            "SHA256SUMS missing bin/{bin}:\n{sums_text}"
        );
    }
    assert!(
        tar_paths.contains(&format!("{tar_top}THIRD-PARTY-NOTICES.txt")),
        "missing THIRD-PARTY-NOTICES.txt in tar listing"
    );
    assert!(!tar_paths.contains(&format!("{tar_top}bin/eva-ears")), "eva-ears is for a Mac only");

    // A Mac has one more program, and its install script takes it along.
    let mac = run_dist(ws, &runner, "macos", "aarch64", &privacy).expect("macos dist");
    check_bundle(&mac.bundle_path).expect("the bundle for a Mac must pass --check");
    let unpacked = tmp.path().join("unpacked");
    let mut archive = TarArchive::new(GzDecoder::new(fs::File::open(&mac.bundle_path).unwrap()));
    archive.unpack(&unpacked).unwrap();
    let folder = unpacked.join(bundle_top_dir("2.3.4", "macos", "aarch64"));
    assert!(folder.join("bin/eva-ears").is_file());
    #[cfg(unix)]
    {
        let bin = tmp.path().join("home-bin");
        let install = |more: &[&str]| {
            let out = Command::new("sh").arg(folder.join("install.sh")).arg("--bin-dir").arg(&bin).args(more).env("HOME", tmp.path()).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        install(&[]);
        assert!(bin.join("eva-ears").is_file() && bin.join("eva-evals").is_file());
        install(&["--uninstall", "--yes"]);
        assert!(!bin.join("eva-ears").exists());
    }
    assert!(
        sums_text.contains("  THIRD-PARTY-NOTICES.txt\n"),
        "SHA256SUMS missing THIRD-PARTY-NOTICES.txt:\n{sums_text}"
    );
    check_bundle(&tar_res.bundle_path).expect("linux bundle check");

    // .zip
    let zip_res = run_dist(ws, &runner, "windows", "x86_64", &privacy).expect("windows dist");
    let zip_top = format!("{}/", bundle_top_dir("2.3.4", "windows", "x86_64"));
    let zip_bytes = fs::read(&zip_res.bundle_path).unwrap();
    let mut zip_archive = ZipArchive::new(Cursor::new(&zip_bytes)).unwrap();
    assert!(zip_archive.len() >= 8);
    for i in 0..zip_archive.len() {
        let file = zip_archive.by_index(i).unwrap();
        let name = file.name().expect("entry name").to_string();
        assert!(name.starts_with(&zip_top), "zip entry `{name}` missing prefix `{zip_top}`");
    }
    check_bundle(&zip_res.bundle_path).expect("windows bundle check");

    // End-to-end unpack + install + uninstall from the unpacked top folder on Unix.
    #[cfg(unix)]
    {
        let unpack_root = tmp.path().join("unpacked");
        fs::create_dir_all(&unpack_root).unwrap();
        let mut unpack_archive = TarArchive::new(GzDecoder::new(Cursor::new(&tar_bytes)));
        unpack_archive.unpack(&unpack_root).expect("unpack tar.gz");

        let unpacked_dir = unpack_root.join(bundle_top_dir("2.3.4", "linux", "x86_64"));
        assert!(unpacked_dir.is_dir(), "expected unpacked top folder");

        let home = tmp.path().join("install-home");
        let bin_dir = tmp.path().join("install-bin");
        fs::create_dir_all(&home).unwrap();

        let inst = Command::new("sh")
            .arg("./install.sh")
            .arg("--bin-dir")
            .arg(&bin_dir)
            .current_dir(&unpacked_dir)
            .env("HOME", &home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .expect("run install.sh from unpacked top folder");
        assert!(
            inst.status.success(),
            "install.sh failed:\n{}\n{}",
            String::from_utf8_lossy(&inst.stdout),
            String::from_utf8_lossy(&inst.stderr)
        );
        for prog in ["eva", "eva-d", "wb", "eva-evals"] {
            assert!(bin_dir.join(prog).is_file(), "expected {prog} installed");
        }

        let uninst = Command::new("sh")
            .arg("./install.sh")
            .arg("--bin-dir")
            .arg(&bin_dir)
            .arg("--uninstall")
            .current_dir(&unpacked_dir)
            .env("HOME", &home)
            .env_remove("EVA_HOME")
            .env("PATH", "/usr/bin:/bin")
            .output()
            .expect("run install.sh --uninstall from unpacked top folder");
        assert!(
            uninst.status.success(),
            "install.sh --uninstall failed:\n{}\n{}",
            String::from_utf8_lossy(&uninst.stdout),
            String::from_utf8_lossy(&uninst.stderr)
        );
        for prog in ["eva", "eva-d", "wb", "eva-evals"] {
            assert!(!bin_dir.join(prog).exists(), "expected {prog} removed");
        }
        assert!(!bin_dir.join(".eva-installed-files").exists());
    }
}

#[cfg(unix)]
#[test]
fn install_sh_macos_quarantine_uses_xattr_and_handles_missing_xattr() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();

    let bundle = tmp.path().join("eva-0.1.0-macos-aarch64");
    build_synthetic_unpacked_bundle(&bundle, "v1");

    // 1. Stand-in xattr records every invocation.
    let fake_tools = tmp.path().join("fake-tools");
    fs::create_dir_all(&fake_tools).unwrap();
    let log_file = tmp.path().join("xattr.log");
    let xattr_path = fake_tools.join("xattr");
    fs::write(
        &xattr_path,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}\"\nexit 0\n",
            log_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&xattr_path, fs::Permissions::from_mode(0o755)).unwrap();

    let path_with_xattr = format!("{}:/usr/bin:/bin", fake_tools.display());
    let bin_dir = tmp.path().join("bin-macos");

    // --dry-run on Darwin mentions clearing quarantine and does not run xattr.
    let dry = Command::new("sh")
        .arg("./install.sh")
        .arg("--dry-run")
        .arg("--bin-dir")
        .arg(&bin_dir)
        .current_dir(&bundle)
        .env("HOME", &home)
        .env("PATH", &path_with_xattr)
        .env("EVA_INSTALL_TEST_OS", "Darwin")
        .output()
        .expect("darwin dry-run");
    assert!(dry.status.success());
    let dry_out = String::from_utf8_lossy(&dry.stdout);
    assert!(
        dry_out.contains("xattr -d com.apple.quarantine"),
        "expected dry-run quarantine message:\n{dry_out}"
    );
    assert!(!log_file.exists(), "dry-run must not invoke xattr");

    // Real install on Darwin calls xattr -d com.apple.quarantine only on installed copies.
    let inst = Command::new("sh")
        .arg("./install.sh")
        .arg("--bin-dir")
        .arg(&bin_dir)
        .current_dir(&bundle)
        .env("HOME", &home)
        .env("PATH", &path_with_xattr)
        .env("EVA_INSTALL_TEST_OS", "Darwin")
        .output()
        .expect("darwin install with fake xattr");
    assert!(
        inst.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&inst.stderr)
    );
    let recorded: Vec<String> = fs::read_to_string(&log_file)
        .expect("read xattr log")
        .lines()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        recorded,
        vec![
            format!("-d com.apple.quarantine {}", bin_dir.join("eva").display()),
            format!("-d com.apple.quarantine {}", bin_dir.join("eva-d").display()),
            format!("-d com.apple.quarantine {}", bin_dir.join("wb").display()),
            format!(
                "-d com.apple.quarantine {}",
                bin_dir.join("eva-evals").display()
            ),
        ]
    );

    // Non-Darwin does not invoke xattr.
    fs::remove_file(&log_file).unwrap();
    let linux_bin = tmp.path().join("bin-linux");
    let linux_inst = Command::new("sh")
        .arg("./install.sh")
        .arg("--bin-dir")
        .arg(&linux_bin)
        .current_dir(&bundle)
        .env("HOME", &home)
        .env("PATH", &path_with_xattr)
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .output()
        .expect("linux install");
    assert!(linux_inst.status.success());
    assert!(!log_file.exists(), "non-macOS must not call xattr");

    // 2. Missing xattr on PATH still succeeds on Darwin.
    let no_xattr_tools = tmp.path().join("no-xattr-tools");
    fs::create_dir_all(&no_xattr_tools).unwrap();
    for tool in [
        "awk", "basename", "chmod", "cp", "dirname", "id", "mkdir", "mv", "rm", "sha256sum",
        "shasum", "tr", "uname",
    ] {
        for dir in ["/usr/bin", "/bin"] {
            let src = Path::new(dir).join(tool);
            if src.exists() {
                let _ = std::os::unix::fs::symlink(&src, no_xattr_tools.join(tool));
                break;
            }
        }
    }
    let bin_no_xattr = tmp.path().join("bin-no-xattr");
    let no_xattr_inst = Command::new("/bin/sh")
        .arg("./install.sh")
        .arg("--bin-dir")
        .arg(&bin_no_xattr)
        .current_dir(&bundle)
        .env("HOME", &home)
        .env("PATH", &no_xattr_tools)
        .env("EVA_INSTALL_TEST_OS", "Darwin")
        .output()
        .expect("darwin install without xattr");
    assert!(
        no_xattr_inst.status.success(),
        "install without xattr should succeed:\n{}\n{}",
        String::from_utf8_lossy(&no_xattr_inst.stdout),
        String::from_utf8_lossy(&no_xattr_inst.stderr)
    );
    for prog in ["eva", "eva-d", "wb", "eva-evals"] {
        assert!(bin_no_xattr.join(prog).is_file());
    }
}

#[test]
fn workspace_eva_and_xtask_crates_share_one_version() {
    let root = workspace_root().expect("workspace root");
    check_workspace_versions(&root).expect("all eva-* crates and xtask must share one version");

    // Synthetic workspace where two crates differ (and wb has its own version, which is allowed).
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path();
    fs::write(
        ws.join("Cargo.toml"),
        "[workspace]\nmembers = [\n  \"crates/eva-cli\",\n  \"crates/eva-setup\",\n  \"crates/xtask\",\n  \"crates/wb\",\n]\n",
    )
    .unwrap();
    for (dir, name, ver) in [
        ("crates/eva-cli", "eva-cli", "0.9.0"),
        ("crates/eva-setup", "eva-setup", "0.8.0"),
        ("crates/xtask", "xtask", "0.1.0"),
        ("crates/wb", "wb", "1.10.0"),
    ] {
        fs::create_dir_all(ws.join(dir)).unwrap();
        fs::write(
            ws.join(dir).join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"{ver}\"\nedition = \"2021\"\n"),
        )
        .unwrap();
    }
    let err = check_workspace_versions(ws).unwrap_err();
    assert!(err.contains("eva-setup (0.8.0)"), "unexpected err: {err}");
    assert!(err.contains("xtask (0.1.0)"), "unexpected err: {err}");
    assert!(!err.contains("wb"), "wb must be allowed its own version: {err}");
}

#[test]
fn checker_reports_older_flat_archive_in_one_plain_sentence() {
    let tmp = TempDir::new().expect("tempdir");

    // Build an older flat .tar.gz archive (no top folder, older 3-binary layout).
    let older_tar_entries = vec![
        ArchiveEntry {
            path: "README.txt".to_string(),
            data: b"Older Eva archive.\n".to_vec(),
            executable: false,
        },
        ArchiveEntry {
            path: "VERSION".to_string(),
            data: b"0.8.0\n".to_vec(),
            executable: false,
        },
        ArchiveEntry {
            path: "bin/eva".to_string(),
            data: b"#!/bin/sh\necho eva\n".to_vec(),
            executable: true,
        },
        ArchiveEntry {
            path: "bin/eva-d".to_string(),
            data: b"#!/bin/sh\necho eva-d\n".to_vec(),
            executable: true,
        },
        ArchiveEntry {
            path: "bin/wb".to_string(),
            data: b"#!/bin/sh\necho wb\n".to_vec(),
            executable: true,
        },
    ];
    let tar_bytes = write_tar_gz(&older_tar_entries, FALLBACK_TIMESTAMP).unwrap();
    let tar_path = write_bundle_and_sha(tmp.path(), "eva-0.8.0-linux-x86_64.tar.gz", &tar_bytes);
    let tar_err = check_bundle(&tar_path).unwrap_err();
    assert_eq!(
        tar_err,
        "This archive was made by an older version and has no top folder."
    );
    assert!(!tar_err.contains('\n'), "error must be one sentence: {tar_err}");
    assert!(!tar_err.contains("missing"), "must not list missing files: {tar_err}");

    // Build an older flat .zip archive as well.
    let older_zip_entries = vec![
        ArchiveEntry {
            path: "README.txt".to_string(),
            data: b"Older Eva archive.\n".to_vec(),
            executable: false,
        },
        ArchiveEntry {
            path: "VERSION".to_string(),
            data: b"0.8.0\n".to_vec(),
            executable: false,
        },
        ArchiveEntry {
            path: "bin/eva.exe".to_string(),
            data: b"MZ eva".to_vec(),
            executable: true,
        },
    ];
    let zip_bytes = write_zip(&older_zip_entries, FALLBACK_TIMESTAMP).unwrap();
    let zip_path = write_bundle_and_sha(tmp.path(), "eva-0.8.0-windows-x86_64.zip", &zip_bytes);
    let zip_err = check_bundle(&zip_path).unwrap_err();
    assert_eq!(
        zip_err,
        "This archive was made by an older version and has no top folder."
    );

    // Wrong top folder (not flat) still reports the top-folder mismatch.
    let wrong_top = sample_entries("other-folder", "", false);
    let wrong_bytes = write_tar_gz(&wrong_top, FALLBACK_TIMESTAMP).unwrap();
    let wrong_path = write_bundle_and_sha(tmp.path(), "eva-0.10.0-linux-x86_64.tar.gz", &wrong_bytes);
    let wrong_err = check_bundle(&wrong_path).unwrap_err();
    assert!(
        wrong_err.contains("not inside top folder"),
        "unexpected err: {wrong_err}"
    );
}

#[cfg(unix)]
#[test]
fn install_sh_uninstall_warns_and_guards_when_data_or_unit_exists() {
    use std::io::Write;
    use std::process::Stdio;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let bin_dir = home.join(".local/bin");
    fs::create_dir_all(&home).unwrap();

    let bundle = tmp.path().join("bundle");
    build_synthetic_unpacked_bundle(&bundle, "v1");

    let install = || {
        let out = Command::new("sh")
            .arg(bundle.join("install.sh"))
            .current_dir(&bundle)
            .env("HOME", &home)
            .env_remove("EVA_HOME")
            .env("PATH", "/usr/bin:/bin")
            .output()
            .expect("install");
        assert!(
            out.status.success(),
            "install failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    install();

    // Create a data folder and a stand-in Linux systemd user unit inside temp HOME.
    let data_dir = home.join(".eva-runtime");
    fs::create_dir_all(&data_dir).unwrap();
    let unit_dir = home.join(".config/systemd/user");
    fs::create_dir_all(&unit_dir).unwrap();
    let unit_file = unit_dir.join("eva-d.service");
    fs::write(
        &unit_file,
        format!(
            "[Unit]\nDescription=Eva\n[Service]\nExecStart={}/eva-d\nEnvironment=\"EVA_HOME={}\"\n",
            bin_dir.display(),
            data_dir.display()
        ),
    )
    .unwrap();

    // 1. No terminal and no --yes -> fails non-zero and removes nothing.
    let no_tty = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--uninstall")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("uninstall no tty");
    assert!(!no_tty.status.success(), "must fail without terminal or --yes");
    let no_tty_out = String::from_utf8_lossy(&no_tty.stdout);
    let no_tty_err = String::from_utf8_lossy(&no_tty.stderr);
    assert!(
        no_tty_out.contains("eva setup remove"),
        "stdout should advise eva setup remove before removal:\n{no_tty_out}"
    );
    assert!(
        no_tty_err.contains("without a terminal") && no_tty_err.contains("--yes"),
        "stderr should explain no-tty refusal:\n{no_tty_err}"
    );
    for prog in ["eva", "eva-d", "wb", "eva-evals"] {
        assert!(bin_dir.join(prog).is_file(), "{prog} must not be removed");
    }
    assert!(bin_dir.join(".eva-installed-files").is_file());

    // 2. --uninstall --dry-run shows warning, planned removals, and manual delete command; changes nothing.
    let dry = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--uninstall")
        .arg("--dry-run")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("uninstall dry-run");
    assert!(
        dry.status.success(),
        "dry-run failed: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_out = String::from_utf8_lossy(&dry.stdout);
    let warn_pos = dry_out
        .find("eva setup remove")
        .expect("dry-run must show pre-removal eva setup remove notice");
    let first_remove_pos = dry_out
        .find("[dry-run] Would remove")
        .expect("dry-run must list planned removals");
    assert!(
        warn_pos < first_remove_pos,
        "eva setup remove advice must appear BEFORE removals:\n{dry_out}"
    );
    let after_removals = &dry_out[first_remove_pos..];
    assert!(
        !after_removals.contains("eva setup remove"),
        "must not mention eva setup remove after removals:\n{dry_out}"
    );
    assert!(
        after_removals.contains(&format!("rm -rf -- \"{}\"", data_dir.display())),
        "dry-run must show manual delete command:\n{dry_out}"
    );
    for prog in ["eva", "eva-d", "wb", "eva-evals"] {
        assert!(bin_dir.join(prog).is_file(), "dry-run must not remove {prog}");
    }
    assert!(data_dir.is_dir());
    assert!(unit_file.is_file());

    // 3. Interactive terminal answering 'n' cancels and removes nothing.
    let mut child = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--uninstall")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("EVA_INSTALL_TEST_TTY", "1")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn interactive uninstall");
    child.stdin.as_mut().unwrap().write_all(b"n\n").unwrap();
    let decline = child.wait_with_output().expect("wait interactive uninstall");
    assert!(!decline.status.success(), "declining prompt must exit non-zero");
    for prog in ["eva", "eva-d", "wb", "eva-evals"] {
        assert!(bin_dir.join(prog).is_file(), "declined uninstall must keep {prog}");
    }

    // 4. --uninstall --yes warns before removal, removes all 4 binaries + manifest,
    //    leaves data folder + unit, and prints manual delete command after removal.
    let yes_uninst = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--uninstall")
        .arg("--yes")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("uninstall --yes");
    assert!(
        yes_uninst.status.success(),
        "uninstall --yes failed: {}",
        String::from_utf8_lossy(&yes_uninst.stderr)
    );
    let yes_out = String::from_utf8_lossy(&yes_uninst.stdout);
    let warn_pos = yes_out
        .find("eva setup remove")
        .expect("must warn with eva setup remove before removal");
    let first_remove_pos = yes_out
        .find("Removed ")
        .expect("must print Removed lines");
    assert!(warn_pos < first_remove_pos, "warning must precede removals:\n{yes_out}");
    let after_removals = &yes_out[first_remove_pos..];
    assert!(
        !after_removals.contains("eva setup remove"),
        "must not point to removed eva after removal:\n{yes_out}"
    );
    assert!(
        after_removals.contains(&format!("rm -rf -- \"{}\"", data_dir.display())),
        "must print manual delete command for data folder:\n{yes_out}"
    );
    assert!(
        after_removals.contains(&unit_file.display().to_string()),
        "must mention remaining start-up unit:\n{yes_out}"
    );
    for prog in ["eva", "eva-d", "wb", "eva-evals"] {
        assert!(!bin_dir.join(prog).exists(), "{prog} must be removed");
    }
    assert!(!bin_dir.join(".eva-installed-files").exists());
    assert!(data_dir.is_dir(), "data folder must remain");
    assert!(unit_file.is_file(), "unit file must remain");

    // 5. macOS LaunchAgent stand-in only (no data folder) + EVA_HOME override.
    fs::remove_dir_all(&data_dir).unwrap();
    fs::remove_file(&unit_file).unwrap();
    let plist_dir = home.join("Library/LaunchAgents");
    fs::create_dir_all(&plist_dir).unwrap();
    let plist = plist_dir.join("dev.eva.daemon.plist");
    fs::write(
        &plist,
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>dev.eva.daemon</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}/eva-d</string>\n\t</array>\n</dict>\n</plist>\n",
            bin_dir.display()
        ),
    )
    .unwrap();
    install();

    let mac_no_tty = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--uninstall")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Darwin")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("darwin unit-only no tty");
    assert!(
        !mac_no_tty.status.success(),
        "LaunchAgent alone must trigger confirmation refusal without tty/--yes"
    );

    let custom_data = tmp.path().join("custom-eva-home");
    fs::create_dir_all(&custom_data).unwrap();
    let mac_yes = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--uninstall")
        .arg("--yes")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env("EVA_HOME", &custom_data)
        .env("EVA_INSTALL_TEST_OS", "Darwin")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("darwin --yes with EVA_HOME");
    assert!(mac_yes.status.success());
    let mac_out = String::from_utf8_lossy(&mac_yes.stdout);
    assert!(
        mac_out.contains(&format!("rm -rf -- \"{}\"", custom_data.display())),
        "must name EVA_HOME in manual delete command:\n{mac_out}"
    );
    assert!(mac_out.contains(&plist.display().to_string()));
}

#[cfg(unix)]
#[test]
fn install_sh_uninstall_leaves_other_eva_unit_and_default_data_alone() {
    use std::process::Stdio;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let other_bin = home.join(".local/bin");
    let test_bin = tmp.path().join("test-bin");
    let default_data = home.join(".eva-runtime");
    fs::create_dir_all(&other_bin).unwrap();
    fs::create_dir_all(&default_data).unwrap();

    let unit_dir = home.join(".config/systemd/user");
    fs::create_dir_all(&unit_dir).unwrap();
    let other_unit = unit_dir.join("eva-d.service");
    fs::write(
        &other_unit,
        format!(
            "[Unit]\nDescription=Eva\n[Service]\nExecStart={}/eva-d\n",
            other_bin.display()
        ),
    )
    .unwrap();

    let bundle = tmp.path().join("bundle");
    build_synthetic_unpacked_bundle(&bundle, "0.9.9");

    let inst = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&test_bin)
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("install into test_bin");
    assert!(
        inst.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&inst.stderr)
    );

    // Uninstall test_bin without EVA_HOME and without --yes (non-TTY):
    // must succeed without prompting, leave other Eva's unit & default data alone,
    // and print no rm -rf and no eva setup remove.
    let uninst = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&test_bin)
        .arg("--uninstall")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("uninstall test_bin");
    assert!(
        uninst.status.success(),
        "uninstall must succeed when only another Eva's files exist:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&uninst.stdout),
        String::from_utf8_lossy(&uninst.stderr)
    );
    let out = String::from_utf8_lossy(&uninst.stdout);
    assert!(
        out.contains(&format!(
            "Start-up unit {} belongs to another Eva on this computer and is left alone.",
            other_unit.display()
        )),
        "stdout:\n{out}"
    );
    assert!(
        out.contains(&format!(
            "Data folder {} belongs to another Eva on this computer and is left alone.",
            default_data.display()
        )),
        "stdout:\n{out}"
    );
    assert!(!out.contains("rm -rf"), "must not print rm -rf:\n{out}");
    assert!(
        !out.contains("eva setup remove"),
        "must not print eva setup remove:\n{out}"
    );
    for prog in ["eva", "eva-d", "wb", "eva-evals"] {
        assert!(!test_bin.join(prog).exists(), "{prog} must be removed");
    }
    assert!(!test_bin.join(".eva-installed-files").exists());
    assert!(!test_bin.join(".eva-install-meta").exists());
    assert!(other_unit.is_file(), "other Eva unit must remain");
    assert!(default_data.is_dir(), "other Eva data folder must remain");
}

#[cfg(unix)]
#[test]
fn install_sh_uninstall_own_unit_and_unused_default_folder() {
    use std::process::Stdio;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let bin_dir = tmp.path().join("my-bin");
    let default_data = home.join(".eva-runtime");
    fs::create_dir_all(&default_data).unwrap();

    let bundle = tmp.path().join("bundle");
    build_synthetic_unpacked_bundle(&bundle, "0.9.9");

    let install = || {
        let out = Command::new("sh")
            .arg(bundle.join("install.sh"))
            .arg("--bin-dir")
            .arg(&bin_dir)
            .current_dir(&bundle)
            .env("HOME", &home)
            .env_remove("EVA_HOME")
            .env("EVA_INSTALL_TEST_OS", "Linux")
            .env("PATH", "/usr/bin:/bin")
            .output()
            .expect("install");
        assert!(out.status.success());
    };

    // Case A: unit points into this bin_dir -> named as this install's.
    install();
    let unit_dir = home.join(".config/systemd/user");
    fs::create_dir_all(&unit_dir).unwrap();
    let own_unit = unit_dir.join("eva-d.service");
    fs::write(
        &own_unit,
        format!(
            "[Unit]\nDescription=Eva\n[Service]\nExecStart={}/eva-d\n",
            bin_dir.display()
        ),
    )
    .unwrap();

    let with_unit = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&bin_dir)
        .arg("--uninstall")
        .arg("--yes")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("uninstall with own unit");
    assert!(with_unit.status.success());
    let out_a = String::from_utf8_lossy(&with_unit.stdout);
    assert!(
        out_a.contains(&format!("  start-up unit: {}", own_unit.display())),
        "own unit must be named as this install's:\n{out_a}"
    );
    assert!(
        out_a.contains("eva setup remove"),
        "must advise eva setup remove for own unit:\n{out_a}"
    );
    assert!(
        out_a.contains(&format!("rm -rf -- \"{}\"", default_data.display())),
        "must print delete line for unused own data folder:\n{out_a}"
    );
    assert!(!out_a.contains("belongs to another Eva"));

    // Case B: no unit and unused default folder -> named as this install's, delete line printed.
    fs::remove_file(&own_unit).unwrap();
    install();
    let no_unit = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&bin_dir)
        .arg("--uninstall")
        .arg("--yes")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("uninstall with no unit and unused default folder");
    assert!(no_unit.status.success());
    let out_b = String::from_utf8_lossy(&no_unit.stdout);
    assert!(
        out_b.contains(&format!("  data folder:   {}", default_data.display())),
        "unused default folder must be named:\n{out_b}"
    );
    assert!(
        out_b.contains(&format!("rm -rf -- \"{}\"", default_data.display())),
        "delete line must be printed:\n{out_b}"
    );
}

#[cfg(unix)]
#[test]
fn install_sh_uninstall_with_eva_home_ignores_default_folder() {
    use std::process::Stdio;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let bin_dir = tmp.path().join("scratch-bin");
    let default_data = home.join(".eva-runtime");
    let scratch_data = tmp.path().join("scratch-eva-home");
    fs::create_dir_all(&default_data).unwrap();
    fs::create_dir_all(&scratch_data).unwrap();

    let bundle = tmp.path().join("bundle");
    build_synthetic_unpacked_bundle(&bundle, "0.9.9");

    let inst = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&bin_dir)
        .current_dir(&bundle)
        .env("HOME", &home)
        .env("EVA_HOME", &scratch_data)
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("install");
    assert!(inst.status.success());

    let uninst = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&bin_dir)
        .arg("--uninstall")
        .arg("--yes")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env("EVA_HOME", &scratch_data)
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("uninstall with EVA_HOME");
    assert!(uninst.status.success());
    let out = String::from_utf8_lossy(&uninst.stdout);
    let err = String::from_utf8_lossy(&uninst.stderr);
    assert!(
        out.contains(&format!("rm -rf -- \"{}\"", scratch_data.display())),
        "must name scratch EVA_HOME folder:\n{out}"
    );
    assert!(
        !out.contains(&default_data.display().to_string()),
        "default ~/.eva-runtime must not be mentioned:\n{out}"
    );
    assert!(
        !err.contains(&default_data.display().to_string()),
        "default ~/.eva-runtime must not be mentioned in stderr:\n{err}"
    );
}

#[cfg(unix)]
#[test]
fn install_sh_uninstall_skips_delete_line_when_data_folder_in_use() {
    use std::net::TcpListener;
    use std::process::Stdio;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
    let port = listener.local_addr().unwrap().port();

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let bin_dir = tmp.path().join("live-bin");
    let data_dir = home.join(".eva-runtime");
    fs::create_dir_all(&data_dir).unwrap();
    fs::write(
        data_dir.join("eva.toml"),
        format!("[server]\nbind = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();

    let bundle = tmp.path().join("bundle");
    build_synthetic_unpacked_bundle(&bundle, "0.9.9");

    let inst = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&bin_dir)
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("install");
    assert!(inst.status.success());

    let uninst = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&bin_dir)
        .arg("--uninstall")
        .arg("--yes")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("uninstall while port is listening");
    assert!(uninst.status.success());
    let out = String::from_utf8_lossy(&uninst.stdout);
    assert!(
        !out.contains("rm -rf"),
        "must never print rm -rf when daemon port is listening:\n{out}"
    );
    assert!(
        out.contains("in use") && out.contains(&port.to_string()),
        "must say data folder is in use and name the port:\n{out}"
    );
    assert!(
        out.contains("Stop") || out.contains("stop"),
        "must explain how to stop it first:\n{out}"
    );
    drop(listener);
}

#[cfg(unix)]
#[test]
fn install_sh_uninstall_macos_launchd_ownership() {
    use std::process::Stdio;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let other_bin = home.join(".local/bin");
    let test_bin = tmp.path().join("mac-test-bin");
    let default_data = home.join(".eva-runtime");
    fs::create_dir_all(&other_bin).unwrap();
    fs::create_dir_all(&default_data).unwrap();

    let plist_dir = home.join("Library/LaunchAgents");
    fs::create_dir_all(&plist_dir).unwrap();
    let plist = plist_dir.join("dev.eva.daemon.plist");
    fs::write(
        &plist,
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
             \t<key>Label</key>\n\
             \t<string>dev.eva.daemon</string>\n\
             \t<key>ProgramArguments</key>\n\
             \t<array>\n\
             \t\t<string>{}/eva-d</string>\n\
             \t</array>\n\
             \t<key>EnvironmentVariables</key>\n\
             \t<dict>\n\
             \t\t<key>EVA_HOME</key>\n\
             \t\t<string>{}</string>\n\
             \t</dict>\n\
             </dict>\n\
             </plist>\n",
            other_bin.display(),
            default_data.display()
        ),
    )
    .unwrap();

    let bundle = tmp.path().join("bundle");
    build_synthetic_unpacked_bundle(&bundle, "0.9.9");

    let inst = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&test_bin)
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Darwin")
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("mac install");
    assert!(inst.status.success());
    let inst_out = String::from_utf8_lossy(&inst.stdout);
    assert!(
        inst_out.contains("eva setup --no-autostart")
            && inst_out.contains("Installing beside another Eva"),
        "mac install must show --no-autostart hint when another launchd unit exists:\n{inst_out}"
    );

    // Uninstall test_bin: launchd plist belongs to other_bin -> left alone, no rm -rf.
    let uninst = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&test_bin)
        .arg("--uninstall")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Darwin")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("mac uninstall");
    assert!(uninst.status.success());
    let out = String::from_utf8_lossy(&uninst.stdout);
    assert!(
        out.contains(&format!(
            "Start-up unit {} belongs to another Eva on this computer and is left alone.",
            plist.display()
        )),
        "stdout:\n{out}"
    );
    assert!(
        out.contains(&format!(
            "Data folder {} belongs to another Eva on this computer and is left alone.",
            default_data.display()
        )),
        "stdout:\n{out}"
    );
    assert!(!out.contains("rm -rf"), "must not print rm -rf:\n{out}");
    assert!(
        !out.contains("eva setup remove"),
        "must not print eva setup remove:\n{out}"
    );
}

#[cfg(unix)]
#[test]
fn install_sh_uninstall_ambiguous_ownership_prints_cannot_tell() {
    use std::process::Stdio;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let bin_dir = tmp.path().join("ambig-bin");
    let default_data = home.join(".eva-runtime");
    fs::create_dir_all(&default_data).unwrap();

    // Unparseable unit file without ExecStart makes ownership of default data ambiguous.
    let unit_dir = home.join(".config/systemd/user");
    fs::create_dir_all(&unit_dir).unwrap();
    fs::write(unit_dir.join("eva-d.service"), "[Unit]\nDescription=Eva\n").unwrap();

    let bundle = tmp.path().join("bundle");
    build_synthetic_unpacked_bundle(&bundle, "0.9.9");

    let inst = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&bin_dir)
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("install");
    assert!(inst.status.success());

    let uninst = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&bin_dir)
        .arg("--uninstall")
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("uninstall with ambiguous unit");
    assert!(uninst.status.success());
    let out = String::from_utf8_lossy(&uninst.stdout);
    assert!(
        out.contains(&format!(
            "I can not tell whether {} belongs to this install.",
            default_data.display()
        )),
        "stdout:\n{out}"
    );
    assert!(!out.contains("rm -rf"), "must not print rm -rf:\n{out}");
}

#[cfg(unix)]
#[test]
fn install_sh_install_hint_warns_when_other_eva_unit_exists() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let other_bin = home.join(".local/bin");
    let test_bin = tmp.path().join("second-bin");
    fs::create_dir_all(&other_bin).unwrap();

    let unit_dir = home.join(".config/systemd/user");
    fs::create_dir_all(&unit_dir).unwrap();
    fs::write(
        unit_dir.join("eva-d.service"),
        format!(
            "[Unit]\nDescription=Eva\n[Service]\nExecStart={}/eva-d\n",
            other_bin.display()
        ),
    )
    .unwrap();

    let bundle = tmp.path().join("bundle");
    build_synthetic_unpacked_bundle(&bundle, "0.9.9");

    // Dry-run and real install into second-bin both warn about other Eva's unit.
    for extra in [vec!["--dry-run"], vec![]] {
        let mut cmd = Command::new("sh");
        cmd.arg(bundle.join("install.sh"))
            .arg("--bin-dir")
            .arg(&test_bin);
        for arg in extra {
            cmd.arg(arg);
        }
        let out = cmd
            .current_dir(&bundle)
            .env("HOME", &home)
            .env_remove("EVA_HOME")
            .env("EVA_INSTALL_TEST_OS", "Linux")
            .env("PATH", "/usr/bin:/bin")
            .output()
            .expect("install");
        assert!(out.status.success());
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("eva setup --no-autostart"),
            "must mention eva setup --no-autostart:\n{stdout}"
        );
        assert!(
            stdout.contains("Installing beside another Eva"),
            "must point to README section:\n{stdout}"
        );
    }

    // Re-installing into other_bin itself (own unit, not another Eva) must NOT print the hint.
    let own_reinstall = Command::new("sh")
        .arg(bundle.join("install.sh"))
        .arg("--bin-dir")
        .arg(&other_bin)
        .current_dir(&bundle)
        .env("HOME", &home)
        .env_remove("EVA_HOME")
        .env("EVA_INSTALL_TEST_OS", "Linux")
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("reinstall into own bin");
    assert!(own_reinstall.status.success());
    let own_out = String::from_utf8_lossy(&own_reinstall.stdout);
    assert!(
        !own_out.contains("eva setup --no-autostart"),
        "must not warn about another Eva when unit belongs to this bin dir:\n{own_out}"
    );
}

#[test]
fn shared_build_account_names_are_not_treated_as_a_persons_name() {
    // A build service runs as `runner`; the shipped README says "workbench runner".
    for name in ["runner", "Runner", "runneradmin", "root", "ubuntu", " ci "] {
        assert!(xtask::scan::is_shared_account_name(name), "{name}");
    }
    // A real account name is still looked for.
    for name in ["alice", "alice-builder", "builder", "fakeuser", ""] {
        assert!(!xtask::scan::is_shared_account_name(name), "{name}");
    }

    // With a personal account name the check still refuses a text that contains it.
    let info = HostPrivacyInfo { usernames: vec!["alice".to_string()], ..Default::default() };
    let refused = scan_text_entries([("README.txt", "built by alice on a laptop")], &info);
    assert!(refused.is_err());
}

#[test]
fn checker_requires_non_empty_third_party_notices() {
    let tmp = TempDir::new().expect("tempdir");

    let mut missing = sample_entries("no-notices", "", false);
    missing.retain(|e| e.path != "no-notices/THIRD-PARTY-NOTICES.txt");
    rebuild_sha256sums("no-notices", &mut missing);
    let bytes = write_tar_gz(&missing, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "no-notices.tar.gz", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert_eq!(err, "Bundle is missing required file `THIRD-PARTY-NOTICES.txt`.");

    let mut empty = sample_entries("empty-notices", ".exe", false);
    for e in &mut empty {
        if e.path == "empty-notices/THIRD-PARTY-NOTICES.txt" {
            e.data = Vec::new();
        }
    }
    rebuild_sha256sums("empty-notices", &mut empty);
    let bytes = write_zip(&empty, FALLBACK_TIMESTAMP).unwrap();
    let path = write_bundle_and_sha(tmp.path(), "empty-notices.zip", &bytes);
    let err = check_bundle(&path).unwrap_err();
    assert_eq!(err, "Required file `THIRD-PARTY-NOTICES.txt` in bundle is empty.");
}

fn notices_test_workspace(ws: &Path) {
    fs::create_dir_all(ws.join("crates/eva-cli")).unwrap();
    fs::write(
        ws.join("crates/eva-cli/Cargo.toml"),
        "[package]\nname = \"eva-cli\"\nversion = \"1.2.3\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(ws.join("dist-notes")).unwrap();
    let real_root = workspace_root().expect("workspace root");
    for name in ["README.txt", "install.sh", "install.ps1"] {
        fs::copy(
            real_root.join("dist-notes").join(name),
            ws.join("dist-notes").join(name),
        )
        .unwrap();
    }
}

fn notices_test_runner(ws: &Path, metadata: String) -> FakeRunner {
    let ws_clone = ws.to_path_buf();
    FakeRunner::new(move |spec| {
        if let Some(reply) = fake_toolchain_reply(spec, &metadata) {
            return Ok(reply);
        }
        if spec.program == "cargo" {
            let rel = ws_clone.join("target/release");
            fs::create_dir_all(&rel).unwrap();
            for bin in ["eva", "eva-d", "wb", "eva-evals"] {
                fs::write(rel.join(bin), format!("#!/bin/sh\necho {bin}\n")).unwrap();
            }
        }
        Ok(CommandOutput {
            status_code: 0,
            stdout: "1733280000\n".to_string(),
            stderr: String::new(),
        })
    })
}

#[test]
fn run_dist_ships_the_generated_notices_text() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path();
    notices_test_workspace(ws);
    let metadata = fixture_metadata(&ws.join("deps")).to_string();
    let expected = xtask::notices::notices_from_cargo(
        &metadata,
        common::FIXTURE_TREE,
        common::FIXTURE_TRIPLE,
    )
    .expect("fixture notices");
    let runner = notices_test_runner(ws, metadata);
    let privacy = HostPrivacyInfo {
        home_paths: vec!["/home/fakeuser".to_string()],
        usernames: vec!["fakeuser".to_string()],
        hostnames: vec!["fakehost".to_string()],
    };

    let res = run_dist(ws, &runner, "linux", "x86_64", &privacy).expect("run_dist");
    let first_bytes = fs::read(&res.bundle_path).unwrap();
    let top = bundle_top_dir("1.2.3", "linux", "x86_64");
    let mut archive = TarArchive::new(GzDecoder::new(Cursor::new(&first_bytes)));
    let mut shipped = String::new();
    for item in archive.entries().unwrap() {
        let mut entry = item.unwrap();
        let p = entry.path().unwrap().to_string_lossy().into_owned();
        if p == format!("{top}/THIRD-PARTY-NOTICES.txt") {
            use std::io::Read;
            entry.read_to_string(&mut shipped).unwrap();
        }
    }
    assert_eq!(shipped, expected);

    // Building again gives the same bytes.
    let again = run_dist(ws, &runner, "linux", "x86_64", &privacy).expect("run_dist again");
    assert_eq!(fs::read(&again.bundle_path).unwrap(), first_bytes);
}

#[test]
fn run_dist_refuses_a_disallowed_licence_before_building() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path();
    notices_test_workspace(ws);
    let mut meta = fixture_metadata(&ws.join("deps"));
    set_package_field(&mut meta, "gamma", "license", serde_json::json!("AGPL-3.0-only"));
    let runner = notices_test_runner(ws, meta.to_string());
    let privacy = HostPrivacyInfo::default();

    let err = run_dist(ws, &runner, "linux", "x86_64", &privacy).unwrap_err();
    assert!(err.contains("`gamma 2.0.0`"), "unexpected err: {err}");
    assert!(err.contains("AGPL-3.0-only"), "unexpected err: {err}");
    assert!(
        !runner
            .calls()
            .iter()
            .any(|c| c.program == "cargo" && c.args.first().map(String::as_str) == Some("build")),
        "must not build when the licence check fails"
    );
    assert!(!ws.join("target/dist").exists());
}

#[test]
fn run_dist_refuses_notices_containing_the_builders_user_name() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path();
    notices_test_workspace(ws);
    let runner = notices_test_runner(ws, fixture_metadata(&ws.join("deps")).to_string());
    // "Demo Author" is an author of a fixture package without a licence file.
    let privacy = HostPrivacyInfo {
        home_paths: vec![],
        usernames: vec!["demo author".to_string()],
        hostnames: vec![],
    };
    let err = run_dist(ws, &runner, "linux", "x86_64", &privacy).unwrap_err();
    assert_eq!(
        err,
        "Refusing to bundle `THIRD-PARTY-NOTICES.txt`: it contains the building computer's user name."
    );
}
