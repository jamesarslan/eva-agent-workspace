# Getting started

This guide takes you from installing Eva to a running background service, the web interface, and your first chat.

## 1. Install from a release bundle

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

- Verifies the bundle's `SHA256SUMS` for the script itself and `bin/eva`, `bin/eva-d`, `bin/wb` and `bin/eva-evals`.
- Copies `eva`, `eva-d`, `wb` and `eva-evals` into your personal bin folder: `~/.local/bin` on Linux/macOS or `%LOCALAPPDATA%\Programs\Eva` on Windows.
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
- `--uninstall` (`-Uninstall` on Windows) — remove only the files listed in `.eva-installed-files` and `.eva-installed-files` itself. Previous `*.previous` backups, other files in the bin folder, and your `EVA_HOME` data and settings are left untouched; run `eva setup remove` to remove Eva's start-up unit and data folder.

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

When the browser asks for your sign-in token, copy it to the clipboard without printing it to your terminal:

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

You can also chat from the terminal in your current folder:

```sh
eva chat
```

`eva chat` automatically finds a running local model server on loopback. To point at a specific server or model explicitly:

```sh
eva chat --server http://127.0.0.1:8081 --model Qwen3.5-9B
```

To run a single task instead of an interactive loop:

```sh
eva run "List the files in this folder and summarize the project layout"
```

By default, Eva asks before writing files, running commands, or calling plugin tools that are not on your allowlist. Pass `--allow files` to skip file-edit prompts, or `--allow all` to skip file and command prompts. See [Plugins](plugins.md) for using plugins with `--plugin`, `--plugins`, and `--allow-tool`, and [Web reading](web-reading.md) for `read_page` and `web.reader_url`.

## 6. Explore the web interface without a model server

If you want to preview every web view with neutral sample data before starting `eva-d` or a model server, run:

```sh
cargo run -p eva-web --example preview
```

Then open `http://127.0.0.1:8787`. See [Web interface](web.md) for a tour of all seven views.
