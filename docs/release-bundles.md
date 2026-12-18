# Release bundles

Eva includes a Rust build helper in `crates/xtask` that packages the four shipped programs (`eva`, `eva-d`, `wb` and `eva-evals`) into a deterministic archive with a SHA-256 checksum sidecar. Nothing is uploaded, pushed, or published; publishing a release is the job of the release workflow (`.github/workflows/release.yml`), which runs the same commands for five platforms when a version tag is pushed.

## Building a bundle

From the repository root:

```sh
cargo run -p xtask -- dist
```

This builds `eva`, `eva-d`, `wb` and `eva-evals` in release mode (`--release --locked`) with path-prefix remapping and stripped debug/symbol tables, scans both text files and compiled binaries for the building computer's private details, and writes two files into `target/dist/`:

- `eva-<version>-<os>-<arch>.tar.gz` (on Linux and macOS) or `.zip` (on Windows)
- `eva-<version>-<os>-<arch>.<ext>.sha256`

To inspect the release binary sizes without creating an archive (building them first if missing):

```sh
cargo run -p xtask -- sizes
```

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
cargo run -p xtask -- dist --check target/dist/eva-0.11.0-linux-x86_64.tar.gz
```

## What is inside a bundle

Every archive unpacks into one top-level folder named like the archive (`eva-<version>-<os>-<arch>/`). Inside that folder are:

| Entry | Purpose |
|---|---|
| `bin/eva` (or `bin/eva.exe`) | The `eva` command-line tool (mode `0755`). |
| `bin/eva-d` (or `bin/eva-d.exe`) | The background daemon `eva-d` with the embedded web interface (mode `0755`). |
| `bin/eva-tray.exe` *(Windows bundles)* | The native Windows system-tray launcher and `eva-d` supervisor (`WINDOWS_GUI`, no console window). |
| `bin/wb` (or `bin/wb.exe`) | The `wb` worktree runner and security scanner (mode `0755`). |
| `bin/eva-evals` (or `bin/eva-evals.exe`) | The `eva-evals` measuring tool (mode `0755`). |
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

The installer verifies `SHA256SUMS`, copies `eva`, `eva-d`, `wb` and `eva-evals` into `~/.local/bin` (Linux/macOS) or `%LOCALAPPDATA%\Programs\Eva` (Windows), saves replaced copies as `*.previous`, and records the installed file names in `.eva-installed-files`. It never uses `sudo` or an elevated prompt, downloads nothing, and does not touch `EVA_HOME`.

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

## Nothing is uploaded

`xtask` only writes to `target/dist/` on your local machine. It never contacts a registry, Git remote, or release host.
