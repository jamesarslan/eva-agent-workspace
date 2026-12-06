# Checking Eva on Windows

Eva is built and tested on Windows by CI on every push. CI proves the code compiles and the
automated tests pass there. It does not prove that a person can install Eva on a Windows
computer, set it up, and run a worker safely. This page lists what to check at a real Windows
computer.

## 1. What you need

- Windows 10 or 11, PowerShell 7, Git for Windows.
- Rust with the MSVC toolchain (`rustup default stable-x86_64-pc-windows-msvc`) and the
  Visual Studio Build Tools (C++ workload).
- Optional, for the worker checks in section 4: Claude Code or Codex installed and signed in
  by you, with their own unmodified command-line tools.

## 2. Run the automated tests the way CI does

The tests must never touch your real Eva data or your real `wb` registry. On Windows, `wb`
finds its registry through `USERPROFILE`, so point it at a scratch folder first. Pin the
Rust folders before you do, or `cargo` loses its toolchain.

```powershell
$scratch = Join-Path $env:TEMP "eva-check-$PID"
New-Item -ItemType Directory -Force -Path "$scratch\home", "$scratch\eva-home" | Out-Null
if (-not $env:RUSTUP_HOME) { $env:RUSTUP_HOME = Join-Path $env:USERPROFILE ".rustup" }
if (-not $env:CARGO_HOME)  { $env:CARGO_HOME  = Join-Path $env:USERPROFILE ".cargo" }
$env:USERPROFILE = "$scratch\home"
$env:EVA_HOME = "$scratch\eva-home"
$env:EVA_NO_FIXED_PATHS = "1"
cargo build --workspace --locked
cargo test --workspace --locked --no-fail-fast
```

`--no-fail-fast` runs every test file even after one fails, so one run shows every failure.
CI stops at the first failing test file; a green CI run is still the final word.

The browser tests of the web interface are skipped unless a browser is named. To run them,
set `EVA_TEST_BROWSER` to the full path of Chrome, Chromium or Edge before `cargo test`:

```powershell
$env:EVA_TEST_BROWSER = "C:\Program Files\Google\Chrome\Application\chrome.exe"
cargo test -p eva-web --test web_assets
```

The browser starts headless with its own scratch profile. These tests have not been run on
Windows before; treat a failure as a finding about the test on Windows first, and about the
product second.

## 3. Check by hand at the computer

Use a scratch data folder (`$env:EVA_HOME`) for all of this, not your real one.

- **Bundle and install.** `cargo run -p xtask -- dist` writes a `.zip` and its checksum into
  `target\dist\`. Unpack it somewhere else and run `install.ps1`. It must verify `SHA256SUMS`
  and copy the programs in `bin\` (`eva.exe`, `eva-d.exe`, `wb.exe`, `eva-evals.exe`) into
  your personal bin folder.
- **Setup.** `eva setup` asks for the safety level first, with Safe as the answer to Enter.
  It registers the Task Scheduler entry `EvaDaemon` (per user, at sign-in). `eva open` shows
  the web interface. `eva setup token --copy` puts the sign-in token on the clipboard and
  never prints it.
- **Safety level.** `eva level` shows Safe after a fresh setup. `eva level turbo` prints what
  Turbo means and needs the word `turbo` typed. Try it in Windows Terminal, in `cmd.exe` and
  in the old PowerShell console. `eva level turbo --yes` must refuse. In the web interface,
  Settings shows the level and can only lower it. `eva level safe` lowers it again.
- **Nothing Eva starts can raise the level.** With `EVA_STARTED_BY_EVA=1` set in the shell,
  `eva level balanced` must refuse with exit code 2, and `eva level safe` must still work.
- **Projects.** `eva project add C:\some\folder` adds a folder with a drive letter and
  backslashes. In the web interface, **Add project** walks the folders inside your home
  folder and refuses hidden folders and Eva's own data folder.
- **One real worker run at Safe, then at Balanced** (only with a worker you installed and
  signed in yourself). At Safe the worker plans and waits; nothing changes without your
  answer. At Balanced it works in its own Git worktree and your checkout is untouched.
- **Removal.** `eva setup remove --dry-run` shows the plan. `eva setup remove` removes the Task
  Scheduler entry and keeps your data. `--delete-data` also removes the data folder, after a
  second confirmation that you type.

## 4. What to write down

For each item: the command, what happened, and the exact words on screen when it differs from
this page. Open one issue per real defect, with the Windows version and the shell used.
