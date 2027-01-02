# Working in this repository

Eva is one product: a daemon (`eva-d`), a command-line tool (`eva`), a workbench (`wb`), a
measuring tool (`eva-evals`), one web interface, and optional packs. This file is the contract
for anyone who changes it: outside contributors, and the coding agents they work with. Read it
before your first change. [CONTRIBUTING.md](CONTRIBUTING.md) covers the pull request itself.

## Before you call anything done

Run `gates/run.sh`. It must end with `GATES PASSED`. There are four gates: build, tests,
secret scan, private names (the last one is skipped when there is no private-names list on
your computer). Do not weaken, skip or edit the gates to make them pass. If a gate is wrong,
say so in your pull request instead.

## Rules

1. **Shipped code is Rust.** No new Python, Node or shell in the product path. Test
   fixtures, the gate script, and the install and deployment scripts in `dist-notes/` and
   `deploy/` are the exceptions. One more is a single file, and no second one: `crates/eva-app/src/mac/ears.swift`,
   because Apple offers the speech engine of macOS 26 to Swift alone. It holds a few functions
   that Rust calls. What can be Rust is in the Rust beside it.
2. **Nothing private.** No real names of people, companies, customers, repositories,
   machines, home folders, IP addresses, e-mail addresses, bot names, domains or tokens, in
   code, tests, fixtures, docs or commit messages. Use neutral examples: `demo-repo`,
   `/home/user`, `example.com`, `192.0.2.10`, `gpu-box`. Defaults must work for a stranger:
   empty or neutral, and read from config.
3. **A vendor's sign-in stays with the vendor's own program.** Eva runs each vendor's own
   unmodified command-line tool (Claude Code, Codex, Antigravity and so on) and lets it use
   the sign-in already on the machine. Never read, copy, proxy or store the token of such a
   program, never pretend to be one, and never pass its flags that skip its permission checks.
   There is one exception: a sign-in that the provider itself publishes for other programs.
   There Eva registers under her own name, by the provider's own documentation, and asks for
   no more than she needs. She keeps the token as that documentation says, in a private file
   (`0600`) or the vault, and never in logs, exports, backups to other computers, copies of
   the setup or the reach of another agent. She sends it only to that provider, and she can
   sign out. Today this is OpenAI's "Sign in with ChatGPT" (`crates/eva-signin-openai`).
   What a provider forbids stays forbidden: a Claude plan answers only through Claude Code, a
   Google AI plan only through Antigravity, a Grok plan only through Grok's own program.
4. **No home-made cryptography.** For SSH rely on OpenSSH, for TLS on rustls. Report what
   was negotiated; do not reimplement it.
5. **Tests never touch a real install.** Use temporary folders. The gates point
   `USERPROFILE` and `EVA_HOME` at scratch folders for this reason.
   The same holds by hand: never start `eva-d`, and never run `eva` commands that write,
   without `EVA_HOME` set to a temporary folder. With no `EVA_HOME` the programs use the
   default data folder, which on a working computer may belong to a running Eva.
6. **Abilities stay proven.** [docs/parity.md](docs/parity.md) names the tests that prove
   what Eva can do, and a test fails when one of them disappears. If you change or remove
   one of those abilities or tests, update its row in the same pull request.
7. **Small changes, honest reports.** One topic per pull request. Say which commands you
   ran and what they printed. Report a failure as a failure.
8. **Changes arrive as pull requests.** Work on a branch of your fork and open a pull
   request against `main`; the maintainer reviews and merges it. Release publishing is
   normally done by the release workflow from a version tag the maintainer pushes. When the
   maintainer explicitly authorizes a release in the task, an agent may merge the reviewed
   release pull requests, push the matching version tags, and trigger the release workflow.
   Do not publish container images or change repository settings without that same explicit
   authorization.
9. **Plain words** in anything a user reads: command output, the web interface, error
   messages and documentation. Every claim must be true of the code.

## Layout

- `crates/eva-daemon`: the daemon `eva-d` (API, chat, model router, routines, runs).
- `crates/eva-cli`: the command-line tool `eva`.
- `crates/wb`: the workbench command-line tool `wb` (runs, watcher, doctor, scan).
- `crates/eva-web`: the web interface, built into `eva-d`.
- `crates/eva-*`: one library per job; the [README](README.md#repository-layout) lists them.
- `crates/xtask`: release bundles (`cargo run -p xtask --locked -- dist`) and checks.
- `gates/`: the gate runner.
- `docs/`: documentation; `site/`: the project page.

## New crates

- One job per crate, named `eva-<job>`, as a library with tests. Binaries stay thin.
- `#![forbid(unsafe_code)]`, edition 2021, as few dependencies as the job allows, and the
  same versions the other crates use. Add the crate to the workspace `members` in
  `Cargo.toml` and give it the same `version` as `crates/eva-cli` (a test in `crates/xtask`
  checks this).
- Anything that touches the machine (commands, files, ports, network) goes through a small
  trait so tests can inject fakes. Tests never use the network beyond loopback.
