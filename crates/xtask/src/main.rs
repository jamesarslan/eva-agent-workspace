//! Build helpers for this repository: release bundles and their checks.
#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use xtask::check::check_bundle;
use xtask::linux_packages::build_linux_packages;
use xtask::notices::generate_notices;
use xtask::runner::RealRunner;
use xtask::scan::HostPrivacyInfo;
use xtask::sizes::format_human_size;
use xtask::{default_bundle_path, run_dist, run_sizes, workspace_root};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match dispatch(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

fn dispatch(args: &[String]) -> Result<(), String> {
    match args {
        [cmd] if cmd == "dist" => {
            let root = workspace_root()?;
            let runner = RealRunner;
            let privacy = HostPrivacyInfo::collect(&runner, &root);
            let result = run_dist(
                &root,
                &runner,
                std::env::consts::OS,
                std::env::consts::ARCH,
                &privacy,
            )?;
            println!(
                "Built {} ({}, {} bytes)",
                result.bundle_path.display(),
                format_human_size(result.size_bytes),
                result.size_bytes
            );
            println!("Checksum: {} ({})", result.sha256, result.sha256_path.display());
            Ok(())
        }
        [cmd, flag] if cmd == "dist" && flag == "--check" => {
            let root = workspace_root()?;
            let path = default_bundle_path(&root, std::env::consts::OS, std::env::consts::ARCH)?;
            check_bundle(&path)?;
            println!("Bundle OK: {}", path.display());
            Ok(())
        }
        [cmd, flag, bundle] if cmd == "dist" && flag == "--check" => {
            let path = PathBuf::from(bundle);
            check_bundle(&path)?;
            println!("Bundle OK: {}", path.display());
            Ok(())
        }
        [cmd] if cmd == "notices" => {
            let root = workspace_root()?;
            let text = generate_notices(&RealRunner, &root)?;
            print!("{text}");
            Ok(())
        }
        [cmd, flag, out] if cmd == "notices" && flag == "--out" => {
            let root = workspace_root()?;
            let text = generate_notices(&RealRunner, &root)?;
            fs::write(out, text).map_err(|e| format!("could not write `{out}`: {e}"))?;
            Ok(())
        }
        [cmd, bundle] if cmd == "linux-packages" => {
            let root = workspace_root()?;
            let bundle = PathBuf::from(bundle);
            for package in build_linux_packages(&root, &bundle, &root.join("target/dist"))? {
                println!("Built {}", package.display());
            }
            Ok(())
        }
        [cmd, rest @ ..] if cmd == "mac-app" => {
            let image = xtask::mac_app::command(&workspace_root()?, rest)?;
            println!("Built {}", image.display());
            Ok(())
        }
        [cmd, repository, out] if cmd == "agent-repo" => {
            let out = PathBuf::from(out);
            let crates = xtask::agent_repo::make(&workspace_root()?, &RealRunner, repository, &out)?;
            println!("Wrote {} with {} crates: {}", out.display(), crates.len(), crates.join(", "));
            Ok(())
        }
        [cmd, repository, out] if cmd == "package-manifests" => {
            use std::io::Write;
            let folder = PathBuf::from(out);
            let sums = fs::read_to_string(folder.join("SHA256SUMS")).map_err(|e| format!("Cannot read SHA256SUMS: {e}"))?;
            let manifests = xtask::manifests::render(&sums, repository)?;
            for (file, _) in &manifests {
                if folder.join(file).exists() {
                    return Err(format!("A file named {file} already exists. Choose a clean output folder."));
                }
            }
            for (file, contents) in manifests {
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(folder.join(file))
                    .and_then(|mut output| output.write_all(contents.as_bytes()))
                    .map_err(|e| format!("Cannot write {file}: {e}"))?;
                println!("Wrote {file}");
            }
            Ok(())
        }
        [cmd] if cmd == "docs-site" => {
            let (out, pages) = xtask::docs_site::write(&workspace_root()?)?;
            println!("Wrote {pages} pages to {}", out.display());
            Ok(())
        }
        [cmd] if cmd == "sizes" => {
            let root = workspace_root()?;
            let runner = RealRunner;
            let report = run_sizes(&root, &runner, std::env::consts::EXE_SUFFIX)?;
            print!("{report}");
            Ok(())
        }
        _ => Err(
            "Usage: cargo run -p xtask -- <dist | dist --check [<bundle>] | linux-packages <bundle> | notices [--out <file>] | mac-app <programs> <out> | agent-repo <owner/name> <folder> | package-manifests <owner/name> <folder> | docs-site | sizes>."
                .to_string(),
        ),
    }
}
