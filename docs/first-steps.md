# First steps

This page walks from an unpacked Eva release bundle to your first answer.

## 1. Install the programs

Open a terminal inside the unpacked bundle folder and run the install script:

```sh
# Linux / macOS
./install.sh --dry-run
./install.sh
```

On Windows (PowerShell):

```powershell
.\install.ps1 -DryRun
.\install.ps1
```

The script checks `SHA256SUMS` and copies `eva`, `eva-d`, `wb`, and `eva-evals` into your personal bin folder without root or downloads.

On Windows, the installer prints a PowerShell command that runs the copy you just installed. It works immediately, even when another version is on PATH. If you want an empty profile alongside an existing install, [choose a new data folder](#installing-beside-another-eva) before running setup. Reinstalling the programs keeps your existing settings and chats.

## 2. Run setup

Preview what setup will create, then apply it:

```sh
eva setup --dry-run
eva setup
```

`eva setup` creates your private data folder, writes a loopback-only `eva.toml`, generates a sign-in token, and registers a per-user start-up unit.

## 3. Start the daemon

Check whether the background service is running, and start it if needed:

```sh
eva service status
eva service start
```

If you passed `--no-autostart` during setup, start `eva-d` in a terminal instead:

```sh
eva-d
```

On Windows, if Task Scheduler denies access or you skipped automatic startup, use the PowerShell commands printed by setup. Leave the first window running and open a second one for the remaining commands. You can also run `eva shortcut` from the setup window to start Eva from the desktop on demand.

## 4. Open the web interface

Open Eva in your browser:

```sh
eva open
```

To print the local address without opening a browser, run `eva open --print`.

## 5. Sign in

Copy your sign-in token to the clipboard without printing it to the terminal, then paste it into the sign-in screen:

```sh
eva setup token --copy
```

To see where the token file is stored, run `eva setup token`.

## 6. Pick who answers

On a fresh install, Eva opens the **First steps** guide. It shows a live readiness strip (**Models**, **Connected Agents**, **Plugins**, and **Web Terminal**), what this computer has, what is still needed before Eva can answer, and four clickable starter flows (*Render a 3D scene*, *Plan with choices*, *Run a Freeform task*, and *Inspect connected plugins*).

![First steps guide on desktop](images/first-steps.png)

![First steps guide at phone width](images/first-steps-phone.png)

Choose one way for Eva to answer:

- **Use a pack**: list packs with `eva packs`, preview one with `eva packs plan <id>`, and install it with `eva packs setup <id>`.
- **Use a local model**: start a local model server with `eva serve`.
- **Use a model service**. Under **Who answers in Chat**, expand **Use OpenRouter Free without a local model (Eva Native)**. OpenRouter sends prompts to external providers. Create a key in [OpenRouter settings](https://openrouter.ai/settings/keys). On the computer running Eva, run `eva lanes add openrouter-free --service openrouter --model openrouter/free --key-from-vault`. If Eva is outside PATH, replace `eva` with the executable path printed by the installer. Enter the key at the hidden prompt. Restart Eva so it loads the new model, then send a test question.
- **Use Microsoft FreeHand or a connected CLI agent**: if `freehand`, `omp`, `claude`, `codex`, or `agy` is installed on this computer, pick it right above the Chat composer. For FreeHand, run `eva freehand setup` to install Eva's skills, slash commands, safety hook, and MCP tools, or sign in through the built-in **Web Terminal** (`#/terminal`, for example with the `freehand-login-vertex` or `freehand-login-chatgpt` preset).

For a project session with OMP or FreeHand, keep **Agent default** to use the tool’s own sign-in. To choose a separate OpenRouter Free account, open **Models → Model connections → Add account** and [try one file in Work](model-connections.md). This uses the provider’s API and sends prompts and tool results to external providers. You can try the [settings guide](guide.md) without any account.

## 7. Say hello

If you already use Oh-My-Pi (OMP), choose it under **Who answers in Chat**. It uses its own model settings. If it points at a local server, start that server before asking a question. Choosing **Eva Native** switches back to Eva's configured models. You can try Chat without installing a pack.

Once a model lane or connected agent is answering, open **Chat** in the web interface, pick a starter flow or send a short message, and switch modes (**Chat**, **Freeform**, **Plan**, **Build**) above the composer as needed.

You can also chat from a terminal (including numbered interactive prompts whenever Eva asks clarifying questions):

```sh
eva chat
```

Or run a single prompt:

```sh
eva run "Say hello and tell me what you can help with."
```

## Installing beside another Eva

You can test a second copy of Eva on a computer where one already runs without disturbing the first install. Give the second copy four things of its own:

1. **Its own bin folder**: pass `--bin-dir ~/eva-test/bin` to `./install.sh` (or `-BinDir` to `.\install.ps1`).
2. **Its own `EVA_HOME`**: point `EVA_HOME` at a separate data folder such as `~/eva-test/home`.
3. **Another port**: when port `4310` is already in use, `eva setup` picks the next free loopback port (for example, `4311`) and writes it to `~/eva-test/home/eva.toml`.
4. **`--no-autostart`**: skip registering a second login start-up unit so the existing one stays in charge.

If the first copy is stopped, both copies can choose the same port. Start the first one before setup, or change `bind` under `[server]` in the new `eva.toml` to an unused loopback address such as `"127.0.0.1:4311"` before creating the shortcut.

### Windows PowerShell

From the unpacked folder, run these commands in one window. The environment change lasts for this window and its child processes.

```powershell
$env:EVA_HOME = "$HOME\eva-test\data"
.\install.ps1 -BinDir "$HOME\eva-test\bin"
& "$HOME\eva-test\bin\eva.exe" setup --no-autostart
& "$HOME\eva-test\bin\eva.exe" shortcut
& "$HOME\eva-test\bin\eva.exe" setup token --copy
```

Open the desktop shortcut and paste the sign-in token. If another launcher owns **Eva**, the new shortcut includes its data folder name, for example **Eva (data)**. After changing the port, run the shortcut command again to update the same link. Separate data folders keep Eva's own chats and machines apart. The Sessions view can still discover history from other tools installed under the same Windows account.

### Linux and macOS

Set up and start the second copy:

```sh
./install.sh --bin-dir ~/eva-test/bin
EVA_HOME=~/eva-test/home ~/eva-test/bin/eva setup --no-autostart
EVA_HOME=~/eva-test/home ~/eva-test/bin/eva-d
```

In another terminal, copy its token and open it (listening on port `4311` when `4310` is taken):

```sh
EVA_HOME=~/eva-test/home ~/eva-test/bin/eva setup token --copy
EVA_HOME=~/eva-test/home ~/eva-test/bin/eva open
```

When you are finished with the test copy, uninstall it with the **same `EVA_HOME` set**:

```sh
EVA_HOME=~/eva-test/home ~/eva-test/bin/eva setup remove --dry-run --delete-data
EVA_HOME=~/eva-test/home ~/eva-test/bin/eva setup remove --delete-data
./install.sh --bin-dir ~/eva-test/bin --uninstall
```

If you forget to set `EVA_HOME` when running `eva setup remove`, Eva defaults to `~/.eva-runtime` — your main install. Without `--delete-data`, it removes your main install's start-up unit; with `--delete-data`, it offers to delete your main install's configuration, database, and sign-in token.
