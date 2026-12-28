# Contributing to Eva

Thank you for helping. Eva should work on a problem until it is solved and say openly when it is not. A report of a case where she stopped too early, or said “done” when it was not, helps most.

## Before you start

- **Bugs:** open an issue with the bug template. Say how you installed Eva (release bundle, Docker or source) and what you ran.
- **Ideas:** open an issue with the feature template, or start a discussion if you are not sure yet.
- **Security problems:** never in a public issue. Follow [SECURITY.md](SECURITY.md).
- **Larger changes:** open an issue first so the approach can be agreed before you spend time on it.
- **Code and documentation changes:** fork the repository, work on a branch, and open a pull request against `main`. The maintainer reviews every pull request before it is merged.

Contributor rules for people and coding agents are in [AGENTS.md](AGENTS.md). By contributing you agree that your contribution is licensed under the [MIT License](LICENSE), and you agree to the [Code of Conduct](CODE_OF_CONDUCT.md).

## Principles

- **Rust in the product path:** Shipped code is Rust (`edition = "2021"`, `#![forbid(unsafe_code)]` for new crates). Test fixtures, `gates/run.sh`, and the install and deployment scripts in `dist-notes/` and `deploy/` are the exceptions, and one Swift file for the speech engine of macOS 26, `crates/eva-app/src/mac/ears.swift`.
- **Plain words:** Keep CLI output, UI copy, error messages, and documentation clear and direct.
- **Small, focused changes:** Keep pull requests scoped to one issue or feature with matching tests.
- **No secrets or private data:** Never commit API keys, tokens, personal names, internal hostnames, private IPs, or customer details. Use neutral examples (`demo-repo`, `/home/user`, `example.com`, `192.0.2.10`).

## Building and Testing

Install stable Rust (`rustup`, `cargo`) and a C compiler. For a Windows build, install the Visual Studio C++ build tools and CMake. The x64 build can use the assembly objects shipped with AWS-LC when NASM is unavailable.

```sh
# Build the workspace without modifying Cargo.lock
cargo build --workspace --locked

# Run all workspace tests
cargo test --workspace --locked
```

> **Important:** Never start `eva-d` or run write commands against your real install during development. Always point `EVA_HOME` (and `USERPROFILE` when testing `wb`) to a temporary directory.

## Running the Gates

Before opening a pull request, run the full gate suite:

```sh
./gates/run.sh
```

It must end with `GATES PASSED`. The script runs four checks against isolated scratch directories:

1. **Build:** `cargo build --workspace --locked`
2. **Tests:** `cargo test --workspace --locked`
3. **Secret scan:** `target/debug/wb scan .`
4. **Private names:** checks tracked and untracked files against a private-names list kept outside the repository (`$EVA_PRIVATE_NAMES`, or `~/.config/eva-gates/private-names.txt`). Without such a list this gate is skipped.

Do not weaken or bypass the gates to make a change pass.

Every pull request also runs CI: build, tests and secret scan on Linux, macOS and Windows, and a release bundle built and checked on Linux (`cargo run -p xtask --locked -- dist`, then `dist --check`).

## Coding Style

- Follow standard `rustfmt` formatting and keep builds warning-free.
- Keep binaries thin; place reusable logic in focused library crates (`crates/eva-<job>`).
- Abstract machine/network/filesystem side effects behind small traits so unit tests stay fast, deterministic, and loopback-only.
- Prefer minimal dependencies and reuse workspace crate versions.

## Pull Request Checklist

- [ ] `./gates/run.sh` passes (`GATES PASSED`) with zero warnings and zero test failures.
- [ ] New behavior is covered by deterministic unit or integration tests using temporary directories.
- [ ] No secrets, credentials, internal flags, or private identifiers were introduced.
- [ ] User-visible changes are documented where people look for them, with screenshots for interface changes, and have a line under `## [Unreleased]` in `CHANGELOG.md`.
- [ ] If the change touches an ability listed in `docs/parity.md`, its row is updated.
- [ ] Commits are clean, minimal, and scoped to the issue.

## Releases

Releases are made by the maintainer: the `[Unreleased]` section of `CHANGELOG.md` becomes the new version's section, the version in the crates' `Cargo.toml` files is raised, and a tag `v<version>` is pushed. The release workflow then builds the bundles for Linux, macOS and Windows and the container image, and publishes them with that changelog section as the release text.

Update the release number and archive names in `site/index.html`, `site/guide/index.html`, `site/index.md` and `site/llms.txt` with the release commit. Check the source preview labels against the features in that tag. The Pages workflow keeps the previous site live until the advertised version matches the latest published release. After the release succeeds, run **Deploy site to GitHub Pages** from `main` and check the download links on the published page.
