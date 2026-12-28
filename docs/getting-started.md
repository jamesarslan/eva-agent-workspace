# Getting started

Install Eva with the app, the setup file or the package for your system, connect a model in **First steps**, then [repair a small bug](first-steps.md#a-small-bug-to-repair). The rest of this page is for the terminal, a build from source and a computer without a window.

## 1. Install Eva

**Only need the terminal?** The [standalone installer](https://github.com/jamesarslan/eva-agent-cli#what-the-install-script-does) checks the download and installs one program in your account. Review the script before running it.

macOS or Linux

```sh
curl -fsSL https://raw.githubusercontent.com/jamesarslan/eva-agent-cli/main/install.sh | sh
```

Windows PowerShell

```powershell
irm https://raw.githubusercontent.com/jamesarslan/eva-agent-cli/main/install.ps1 | iex
```

**Build the full workspace from source** in a new folder with Git, stable Rust and a C compiler. On Windows, install the Visual Studio C++ build tools and CMake. This starts setup for the tagged build. Open it afterwards with `./target/debug/eva open`.

```sh
git clone --depth 1 --branch v0.29.0 https://github.com/jamesarslan/eva-agent-workspace.git && cd eva-agent-workspace && cargo build --workspace --locked && ./target/debug/eva setup
```

**Give this to a coding agent**

> Install Eva from https://github.com/jamesarslan/eva-agent-workspace on this computer. Read docs/getting-started.md, check the latest public release and its SHA-256 sums, preserve existing data, then show me the installed version and wait for me to sign in.

### On a Mac: the Eva app

1. Download `Eva-<version>-macos-<arch>.dmg` from the [releases page](https://github.com/jamesarslan/eva-agent-workspace/releases): `aarch64` for Apple silicon, `x86_64` for Intel. The app needs macOS 13 or later.
2. Open the image and drag **Eva** onto **Applications**. If you open Eva straight from the image, she offers to move there herself.
3. Open Eva. One page shows what will be set up: the programs, your data folder and whether Eva starts when you sign in. **Set up Eva** does it.
4. The next page asks for the permissions, one line and one button each. Then you choose a model and start.

The app holds `eva`, `eva-d`, `wb`, `eva-evals` and `eva-ears`, so nothing else is installed. **Use eva in the terminal** on the first page, later in the menu **Eva**, puts links to them into `~/.local/bin`. A new Mac does not look there. If the terminal says `command not found: eva`, run this once and open a new window:

```sh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zprofile
```

When Eva is already on this Mac, the app uses her: the same data folder, the same address and no second service. If the programs there are older, the app offers to update them and keeps the old ones as `*.previous`. If they are newer, it asks you to get the newer app and changes nothing.

**Computers** in the menu bar item opens [the Eva of another computer](machines.md#open-the-eva-of-another-computer) in a window of its own.

An app that was built without Apple's developer signature is stopped by macOS when it is opened for the first time. Then open **System Settings → Privacy & Security** and choose **Open Anyway**. The [release bundle page](release-bundles.md#the-mac-app) says what such a build means for permissions.

### On Windows: the setup file

Download `Eva-<version>-windows-x86_64-setup.exe` from the [releases page](https://github.com/jamesarslan/eva-agent-workspace/releases/latest) and open it. It installs Eva for your account, without an administrator.

Until the file carries a certificate, Windows says **Windows protected your PC**. Choose **More info**, then **Run anyway**. Your browser may ask first: choose **Keep**. A computer with Smart App Control switched on blocks such files, with no way around it.

Leave **Open Eva** ticked at the end. The first start sets Eva up and opens her window, where one press signs you in. After that she sits beside the clock. Her notifications open the page they are about.

An Eva from `install.ps1` is replaced, and your data stays. For an installation without questions, add `/VERYSILENT` to the command.

### On Linux: the package

Download the package for your system from the [releases page](https://github.com/jamesarslan/eva-agent-workspace/releases/latest), install it, and open **Eva** from your applications:

```sh
sudo apt install ./eva_<version>_amd64.deb        # Debian 12, Ubuntu 22.04 or later
sudo dnf install ./eva-<version>-1.x86_64.rpm     # Fedora 36 or later
```

For ARM64, the files end in `_arm64.deb` and `.aarch64.rpm`. The first start sets Eva up, lets her start when you sign in, and opens her window. From a terminal, `eva open --app --start` does the same.

### In the terminal: a release bundle

Download the archive for your system from the [releases page](https://github.com/jamesarslan/eva-agent-workspace/releases): Linux (x86_64 or aarch64), macOS (Apple silicon or Intel) or Windows (x86_64). The archive unpacks into one top-level folder named like the archive (`eva-<version>-<os>-<arch>/`). Unpack it, enter that folder, and run the install script.

On Linux or macOS:

```sh
tar -xzf eva-<version>-<os>-<arch>.tar.gz && cd eva-<version>-<os>-<arch> && ./install.sh
```

On Windows (PowerShell):

```powershell
Expand-Archive eva-<version>-windows-x86_64.zip . ; cd eva-<version>-windows-x86_64 ; .\install.ps1
```

What the install script does:

- Verifies the bundle's `SHA256SUMS` for the script itself and `bin/eva`, `bin/eva-d`, `bin/wb` and `bin/eva-evals`, and on a Mac `bin/eva-ears`.
- Copies `eva`, `eva-d`, `wb` and `eva-evals`, and on a Mac `eva-ears`, into your personal bin folder: `~/.local/bin` on Linux/macOS or `%LOCALAPPDATA%\Programs\Eva` on Windows.
- On macOS, clears the `com.apple.quarantine` mark on the copies it installs.
- Saves any replaced copies with a `.previous` suffix and records the installed file names in `.eva-installed-files`.
- Tells you if the install folder is not yet on your `PATH` and prints the one line to add it.

What the install script does **not** do:

- It never uses `sudo` or requests administrator elevation (and refuses to run as root or from an elevated prompt).
- It never downloads anything from the network.
- It never edits your shell profile or system `PATH`.
- It never starts or stops services, touches your `EVA_HOME` data folder, or runs `eva setup`.

If you prefer to run straight from the unpacked folder without running the install script, use `bin/eva setup` and `bin/eva open` (`bin\eva.exe` on Windows). On macOS, clear the browser quarantine mark on the unpacked folder first:

```sh
xattr -dr com.apple.quarantine .
```

Options:

- `--dry-run` (`-DryRun` on Windows) — print every step without changing any files.
- `--bin-dir DIR` (`-BinDir DIR` on Windows) — install into a different folder instead of the default.
- `--uninstall` (`-Uninstall` on Windows) — remove only the files listed in `.eva-installed-files` and `.eva-installed-files` itself. Previous `*.previous` backups, other files in the bin folder, and your `EVA_HOME` data and settings are left untouched; `eva setup remove` removes her start-up unit, and with `--delete-data` also the data folder.

When the install script finishes, preview and run first-time setup:

```sh
eva setup --dry-run
eva setup
```

`eva setup` creates or tightens your data folder (`~/.eva-runtime` by default, or `EVA_HOME` if set) to owner-only permissions (`0700`), writes a loopback-only `eva.toml` with `chat_engine = "harness"`, generates a random sign-in token in `secrets.env` (`0600`), registers a per-user start-up unit so `eva-d` starts with your computer (skip with `--no-autostart`), checks for a running local model server on loopback, and runs `eva doctor`.

See [Setup and service](setup-and-service.md) for every step, how to copy the sign-in token safely, and how to remove Eva cleanly.

## 2. Build from source

If you are working from a source checkout instead of a release bundle, make sure Rust (edition 2021 toolchain) is installed and build the workspace:

```sh
cargo build --workspace --locked
```

This builds `target/debug/eva`, `target/debug/eva-d`, and `target/debug/wb`. Run the commands below with `target/debug/eva` (or put `target/debug` on your `PATH`):

```sh
target/debug/eva setup --dry-run
target/debug/eva setup
```

## 3. Start the service and open the web interface

If you used `--no-autostart` (or want to run the daemon in the foreground), start `eva-d`:

```sh
eva-d
```

Otherwise, your operating system's start-up unit (`systemd --user` on Linux, `launchd` on macOS, or Task Scheduler on Windows) starts `eva-d` for you. Check its state or read recent logs with:

```sh
eva service status
eva service logs
```

Once `eva-d` is running, open the web interface in your default browser:

```sh
eva open
```

To print the web address without opening a browser (default `http://127.0.0.1:4310/app/`):

```sh
eva open --print
```

`eva open` signs your browser in with a one-time link on this computer. If you need your sign-in token by hand, copy it to the clipboard without printing it to your terminal:

```sh
eva setup token --copy
```

When Eva runs on a server and the browser is on another computer, run `eva setup --server` on the server instead of `eva setup` and open the one-time link it prints; on a server that is already set up for the network, `eva connect` prints a new link. See [Run Eva on a server](server.md).

## 4. Pick a pack or check your computer

If you want Eva to set up a local model runner, a model sized for your computer, and starter-kit helpers in one step, list the five optional packs:

```sh
eva packs
```

Inspect a pack's plan before downloading anything (`eva packs plan <id>`), then apply it with `eva packs setup <id>`. If a local model server is already answering on this computer, Eva reuses it unless you pass `--download-own-model`. See [Packs](packs.md).

You can also inspect your environment, hardware, model recommendation, and matching local model engine directly:

```sh
eva doctor
eva hardware
eva recommend
eva engines
```

To install a local model server build and fetch a model from the built-in catalog, inspect the plan first:

```sh
eva engines plan
eva models
```

Once an OpenAI-compatible local model server (such as `llama-server` or Ollama) is running on loopback, verify Eva sees it:

```sh
eva endpoints
```

Example output when a local `llama.cpp` server is running on port `8081`:

```text
http://127.0.0.1:8081/v1  llama.cpp server  models: Qwen3.5-9B  context: 65,536 tokens
```

## 5. Start a chat

New installs use Eva's own harness (`chat_engine = "harness"`) for chat in the web interface, so agents can read files, read web pages, use starter-kit skills, and use allowed plugin tools. When chat wants to run a command or use a plugin tool that may not run without asking, it pauses and shows an approval card; see [Safety](safety.md) for what the card shows and how approvals work.

To switch between `harness` and `classic` (direct model replies without harness tools), or inspect other settings, use `eva settings`:

```sh
eva settings show
eva settings set chat_engine classic
eva settings set chat_engine harness
```

You can also work with Eva from the terminal, in the folder you are in:

```sh
eva
```

This needs no running service. Eva uses the models she is set up with, and Ctrl+X lists them with those that answer on this computer. For the agents and chats of the web interface, use `eva chat --agent eva`. To point at a specific server or model:

```sh
eva chat --server http://127.0.0.1:8081 --model Qwen3.5-9B
```

To run a single task instead of an interactive loop:

```sh
eva run "List the files in this folder and summarize the project layout"
```

From the [safety level](safety.md#the-safety-level) Balanced on, Eva works in the folder and asks before risky steps, such as `git push`, and app tools that are on **Ask**. At Safe she asks before every file change and command. `--ask changes` or `--ask everything` has her ask more. Pass `--allow files` to skip file-edit prompts, or `--allow all` to skip file and command prompts. `eva run` can use the apps you connected and shared with Eva. See [Plugins](plugins.md) for `--plugin`, `--no-plugins` and `--allow-tool`, and [Web reading](web-reading.md) for `read_page` and `web.reader_url`.

## 6. Explore the web interface without a model server

If you want to preview every web view with neutral sample data before starting `eva-d` or a model server, run:

```sh
cargo run -p eva-web --example preview
```

Then open `http://127.0.0.1:8787`. See [Web interface](web.md) for a tour.

## Not built yet

- **Signed programs.** Windows and macOS warn you at the first start. [Install Eva](#1-install-eva) says what to press.
- **A sandbox on Windows.** [The sandbox for Work](safety.md#per-project-os-sandbox) needs Linux or macOS.
- **A phone app in the stores.** Use the page in the browser of your phone. An [iPhone app](phone.md) is in private testing; there is none for Android.
- **Several people on one Eva.** Everyone with the sign-in token has the same rights.
- **Homebrew, Scoop and WinGet.** [Download the package files](hosting.md#native-installers--packages) for this release and compare them with `SHA256SUMS`.
