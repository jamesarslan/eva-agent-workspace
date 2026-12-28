# Release bundles

For Windows release bundles, install LLVM and put `clang.exe` on PATH. Eva uses it for the C sources in AWS-LC so file names in error reports omit the build account’s home folder. Other native dependencies keep their normal compiler.

Eva includes a Rust build helper in `crates/xtask` that packages the four shipped programs (`eva`, `eva-d`, `wb` and `eva-evals`, and on a Mac also `eva-ears`) into a deterministic archive with a SHA-256 checksum sidecar. Nothing is uploaded, pushed, or published; publishing a release is the job of the release workflow (`.github/workflows/release.yml`), which runs the same commands for five platforms when a version tag is pushed. The workflow also makes the [installers](#installers) from the same programs.

## Building a bundle

From the repository root:

```sh
cargo run -p xtask -- dist
```

This builds these programs in release mode (`--release --locked`) with path-prefix remapping and stripped debug/symbol tables, scans both text files and compiled binaries for the building computer's private details, and writes two files into `target/dist/`:

- `eva-<version>-<os>-<arch>.tar.gz` (on Linux and macOS) or `.zip` (on Windows)
- `eva-<version>-<os>-<arch>.<ext>.sha256`

To inspect the release binary sizes without creating an archive (building them first if missing):

```sh
cargo run -p xtask -- sizes
```

## Package files for Homebrew, Scoop and WinGet

Once you have the five archives, the Windows installer and their verified `SHA256SUMS` in one folder, substitute the publishing repository and folder in this command.

```sh
cargo run --locked -p xtask -- package-manifests owner/repository target/dist
```

This fills the templates in `deploy/packaging/` with the exact download URLs and checksums. Missing files in the checksum list, duplicate entries and malformed digests stop generation. The release workflow checks the downloads before generating `eva.rb`, `eva.json` and `winget-eva.yaml`, then includes those three files in `SHA256SUMS`. Publishing to a community package index is a separate step.

## Third-party notices

Every bundle carries `THIRD-PARTY-NOTICES.txt`. It lists each third-party package that is built into the shipped programs as a normal dependency on the build target (not dev or build dependencies, and not optional dependencies the build leaves off), with its version, licence and repository, and then the licence texts read from each package's source. Identical texts are printed once. The list comes from `cargo tree` and the licences from `cargo metadata`, so no extra tool is needed, and the same `Cargo.lock` and target always give the same bytes.

`dist` stops with a plain message naming the package when a package gives no licence at all, or uses a licence that is not on the allow-list in `crates/xtask/src/notices.rs`.

To write the same file on its own (to standard output when `--out` is left off):

```sh
cargo run -p xtask --locked -- notices --out THIRD-PARTY-NOTICES.txt
```

## Checking a bundle

Verify a bundle's checksum, archive layout, executable permissions, platform install script, in-bundle `SHA256SUMS` digests, a non-empty `THIRD-PARTY-NOTICES.txt`, and absence of unexpected files:

```sh
cargo run -p xtask -- dist --check target/dist/eva-<version>-linux-x86_64.tar.gz
```

## Installers

| File | Made by |
|---|---|
| `Eva-<version>-windows-x86_64-setup.exe` | Inno Setup 6, from `deploy/packaging/windows/eva.iss`. GitHub's Windows runners have it installed, and it makes a small installer for one person that needs no administrator. |
| `Eva-<version>-macos-<arch>.dmg` | `cargo run -p xtask -- mac-app target/release target/dist`, on a Mac. |
| `eva_<version>_<amd64 or arm64>.deb`, `eva-<version>-1.<x86_64 or aarch64>.rpm` | `cargo run -p xtask -- linux-packages target/dist/eva-<version>-linux-<arch>.tar.gz`. It needs no packaging tools and runs on any system. |

The Linux packages hold the programs of the bundle, a menu entry, the icon, a user service that is off until Eva's first start, and the licences. They run with the C library of the computer that built the bundle or a newer one, so the release builds on Ubuntu 22.04.

The workflow installs, starts, updates and removes each Windows and Linux installer before anything is published. To try the Linux packages yourself, use a container:

```sh
docker run --rm -v "$PWD:/eva:ro" debian:12 sh /eva/deploy/packaging/linux/check.sh /eva/target/dist/eva_<version>_amd64.deb
```

To build and try everything without publishing, start the **Release** workflow by hand on GitHub.

### Which checks run

Every pull request and push to `main` runs the full CI suite. The terminal, daemon, web interface
and remaining workspace tests run in parallel on each system. A new workspace member joins the
last group automatically. Linux also checks the terminal agent on its own.

The release workflow can use a successful run from the past 24 hours. Open the **Source** job
summary to see the link. A published tag needs a successful push to `main` at that exact commit.
A manual rehearsal can also use a pull request from the same repository when its tested source
tree matches the requested commit. If a job failed or was skipped, or GitHub cannot confirm the
match, the workflow runs CI again. It always builds and checks the release files.

### Signing

The Windows and Mac installers are signed as soon as the repository has these secrets. Without them they are built all the same, and people have to confirm the first start:

| System | What people see without a signature | Secrets |
|---|---|---|
| Windows | "Windows protected your PC". **More info**, then **Run anyway**. Smart App Control, where it is on, blocks the file. | `EVA_WINDOWS_CERTIFICATE` (a `.pfx` file in base64), `EVA_WINDOWS_CERTIFICATE_PASSWORD` |
| macOS | macOS could not check Eva. **System Settings → Privacy & Security → Open Anyway**. | `EVA_MAC_CERTIFICATE` (a "Developer ID Application" certificate as `.p12` file in base64), `EVA_MAC_CERTIFICATE_PASSWORD`, `EVA_MAC_SIGN_IDENTITY` (its name). For Apple's check also `EVA_MAC_NOTARY_KEY` (the text of the `.p8` file), `EVA_MAC_NOTARY_KEY_ID`, `EVA_MAC_NOTARY_ISSUER` |

A new Windows certificate may still show the message for a while, until enough people have installed Eva.

## What is inside a bundle

Every archive unpacks into one top-level folder named like the archive (`eva-<version>-<os>-<arch>/`). Inside that folder are:

| Entry | Purpose |
|---|---|
| `bin/eva` (or `bin/eva.exe`) | The `eva` command-line tool (mode `0755`). |
| `bin/eva-d` (or `bin/eva-d.exe`) | The background daemon `eva-d` with the embedded web interface (mode `0755`). |
| `bin/eva-tray.exe` *(Windows bundles)* | The native Windows system-tray launcher and `eva-d` supervisor (`WINDOWS_GUI`, no console window). |
| `bin/wb` (or `bin/wb.exe`) | The `wb` worktree runner and security scanner (mode `0755`). |
| `bin/eva-evals` (or `bin/eva-evals.exe`) | The `eva-evals` measuring tool (mode `0755`). |
| `bin/eva-ears` *(Mac bundles)* | Writes English speech down on a Mac with Apple's own chip (mode `0755`). `eva-d` starts it. |
| `install.sh` (in `.tar.gz`) or `install.ps1` (in `.zip`) | Per-user install script that verifies `SHA256SUMS` and copies the binaries into your personal bin folder. |
| `SHA256SUMS` | SHA-256 digests covering the binaries and install script inside the bundle. |
| `README.txt` | Short plain-text getting-started note copied from `dist-notes/README.txt`. |
| `VERSION` | The Eva version string from `crates/eva-cli/Cargo.toml`. |
| `LICENSE` *(if present at workspace root)* | Licence text when the repository includes one. |
| `THIRD-PARTY-NOTICES.txt` | The third-party Rust packages built into the programs, with their licences and licence texts. Generated at build time from `Cargo.lock`. |

Entries are sorted deterministically, stamped with the HEAD Git commit timestamp (or a fixed fallback outside Git), and given normalised permissions and ownership (`uid 0`, `gid 0`) so rebuilding the same commit produces identical archive bytes.

## Installing and uninstalling a bundle

Unpack the archive, enter its folder, and run the install script:

On Linux or macOS:

```sh
tar -xzf eva-<version>-<os>-<arch>.tar.gz && cd eva-<version>-<os>-<arch> && ./install.sh
```

On Windows (PowerShell):

```powershell
Expand-Archive eva-<version>-windows-x86_64.zip . ; cd eva-<version>-windows-x86_64 ; .\install.ps1
```

The installer verifies `SHA256SUMS`, copies `eva`, `eva-d`, `wb` and `eva-evals`, and on a Mac `eva-ears`, into `~/.local/bin` (Linux/macOS) or `%LOCALAPPDATA%\Programs\Eva` (Windows), saves replaced copies as `*.previous`, and records the installed file names in `.eva-installed-files`. It never uses `sudo` or an elevated prompt, downloads nothing, and does not touch `EVA_HOME`.

On macOS, files downloaded in a browser carry a quarantine mark and macOS refuses to run them until it is cleared. `install.sh` clears `com.apple.quarantine` on the copies it installs. If you run Eva straight from the unpacked folder instead, clear the mark there first:

```sh
xattr -dr com.apple.quarantine .
```

To remove the installed programs:

```sh
# Linux / macOS
./install.sh --uninstall
```

```powershell
# Windows (PowerShell)
.\install.ps1 -Uninstall
```

Uninstalling removes only the files listed in `.eva-installed-files` and `.eva-installed-files` itself. Previous backups (`*.previous`), other files in the bin folder, and your `EVA_HOME` data and settings stay untouched. To remove Eva's start-up unit and data folder, run `eva setup remove`.

## Privacy and path stripping

Before writing a bundle, `xtask` takes two precautions so the building computer's paths and names do not leak into the archive:

1. **Path remapping and symbol stripping**: `xtask` passes `--remap-path-prefix` for both the raw and canonicalized spellings of the workspace root (`/src`), `CARGO_HOME` (`/cargo`), and `HOME`/`USERPROFILE` (`/home/user`) — covering symlinked paths such as `/var` → `/private/var` on macOS — along with `-C debuginfo=0`, `-C strip=symbols`, and `-C split-debuginfo=off` on macOS.
2. **Pre-bundle privacy scan**: `xtask` scans `README.txt`, `VERSION`, and any licence file for the building computer's home path, username, and hostname, and scans the raw bytes of `bin/eva`, `bin/eva-d`, `bin/wb` and `bin/eva-evals` for every spelling of the building computer's home path. If any match is found, `dist` refuses to write the bundle and reports which file leaked.

## The repository of the agent alone

`eva` without the daemon, the web pages, the app and the factory is a coding agent for the terminal. It has a repository of its own, and one command makes that repository from this one:

```bash
cargo run -p xtask --locked -- agent-repo OWNER/NAME ../eva-agent-cli
```

Nobody edits the second repository by hand: change the code here and run the command again. It needs a clean, committed state and writes `MADE-FROM.txt` with the version and the commit. It takes `crates/eva-cli` and the crates that it needs, cuts what stands behind the feature `full`, keeps the versions of `Cargo.lock`, and adds the files of `dist-notes/agent` (README, install scripts, checks for GitHub) and `THIRD-PARTY-NOTICES.txt`.

Code of `eva` that needs the running Eva stands behind `#[cfg(feature = "full")]`, always on a line of its own. The normal build has that feature. To build and test the agent here:

```bash
cargo test -p eva-cli --no-default-features --locked
```

## Nothing is uploaded

`xtask` only writes to `target/dist/` on your local machine. It never contacts a registry, Git remote, or release host.

## The Mac app

On a Mac, build the programs with `--release` and hand their folder to `mac-app`:

```sh
cargo build --release --locked -p eva-cli -p eva-runtime -p workbench-cli -p eva-evals -p eva-ears -p eva-app
cargo run -p xtask --locked -- mac-app target/release target/dist
```

This makes `Eva-<version>-macos-<arch>.dmg` and checks it: the signature, one version for all programs, the notices and no private paths. `--try <data folder>` makes a copy to try instead, with another identifier and that data folder built in.

The speech engine of macOS 26 is one Swift file. It needs Xcode 26 or its command line tools, or newer ones. Without them the build prints a warning, and the app has the older engine.

Signing takes its values from the environment only:

| Variable | Value |
|---|---|
| `EVA_MAC_SIGN_IDENTITY` | The name of a `Developer ID Application: …` certificate in the keychain |
| `EVA_MAC_NOTARY_KEY` | Path of the App Store Connect key file (`.p8`) |
| `EVA_MAC_NOTARY_KEY_ID` | Its key ID |
| `EVA_MAC_NOTARY_ISSUER` | Its issuer ID |

Without them the app gets an ad-hoc signature. macOS then stops it at the first start until the person chooses **Open Anyway**. It also takes every new version for another app, so permissions given to the old one may have to be given again.
