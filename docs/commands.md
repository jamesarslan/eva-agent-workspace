# Commands

Use `-h` or `--help` for flags. Use `--json` for one JSON document. The interactive `eva accounts login` command requires a terminal and refuses `--json`. Commands that ask a confirmation question exit with a failure code (`2`) when there is no terminal and you did not pass `--yes`.

Below is the top-level help from `eva --help` (run `eva help all` for every command), followed by reference sections grouped by area:

```text
Eva is a local-first personal AI assistant that runs models on your computer or remote machines.

Usage: eva [OPTIONS] <COMMAND>

Chat (start here):
  chat        Start an interactive chat with Eva
  today       Check pending requests, live sessions, recent runs, proofs, and routines
  setup       Set up Eva on this computer, remove it, or copy the sign-in token
  open        Open Eva's web interface in your default browser
  phone       Connect the iPhone app to this computer
  connect     Connect a browser on another computer
  doctor      Run health checks on this computer
  level       Show or change how much Eva may do on this computer without asking
  templates   Browse starter templates for chat, work, and code factories

More (work and automation):
  work        See active work sessions and start a new one in a project
  accounts    Manage local agent sign-ins for Chat and Work
  session     Inspect, attach to, steer, or answer a live work session
  preset      List ready model presets and coding tool setups
  packs       List, inspect, plan, set up, or remove use-case packs
  plugins     List plugin services and manage saved accounts
  freehand    Set up or check Microsoft FreeHand skills, safety hooks, and Eva tools
  mcp         Serve Eva workspace tools and connected plugins over MCP
  project     Add folders as projects that chats belong to; list, switch off, or remove them
  routines    List, add, run, enable, disable, or remove scheduled routines
  route       Show or change who does the work for new runs, and Eva's first pick
  run         Run a single task with a worker
  factory     Manage saved code factories and run tasks through wb
  machines    Manage saved remote machines over SSH
  look        Inspect a code folder read-only and propose how to check changes
  kits        List, suggest, inspect, and plan starter kits for a project folder
  sessions    List saved chat and worker sessions
  history     Read earlier sessions kept by other agent tools on this computer
  import      Import earlier conversations from ChatGPT or Claude data exports

Build (tune and manage):
  lanes       List, add, enable, disable, reorder, or remove models; change the order Eva uses now
  serve       Start, inspect, read logs for, or stop a local model server
  service     Start, stop, restart, or inspect Eva's background service
  settings    Show, set, or unset Eva's model and provider settings
  models      List models in the built-in catalog, or fetch one to disk
  endpoints   Find running model servers on this computer, or check one address
  recommend   Recommend what local model this computer can run
  engines     Inspect, plan, install, or check updates for local model engines
  hardware    Show this computer's processor, memory, and GPUs
  update      Check installed version, install mode, and safe upgrade instructions
  shortcut    Create, preview, or remove a desktop shortcut for Eva
  hook        Run fast safety checks for coding agent tool calls
  version     Print the version of eva
  help        Print this message or the help of the given subcommand(s)
```

---

## Setup

### `eva setup`

Set up Eva on this computer, remove it, or copy the sign-in token. See [Setup and service](setup-and-service.md) for the full walk-through.

```sh
eva setup --dry-run
eva setup [--yes] [--no-autostart] [--pack <PACK>] [--level <safe|balanced|turbo>]
eva setup --server [--port <PORT>] [--yes] [--dry-run] [--no-autostart]
eva setup token [--copy]
eva setup remove [--dry-run] [--yes] [--delete-data]
```

Example output (`eva setup --dry-run` against a temporary `EVA_HOME`):

```text
Setup plan (dry run — no changes will be made):
1. [already done] The data folder is private to you (/tmp/eva-demo/eva-home).
2. [will do]      Eva will write a default configuration at /tmp/eva-demo/eva-home/eva.toml (listening on 127.0.0.1:4310) with the local model lane (llama.cpp server: Qwen3.5-9B).
3. [will do]      Eva will create a random sign-in token at /tmp/eva-demo/eva-home/secrets.env, private to you (mode 600).
4. [will do]      Eva will install and enable the systemd user unit at /home/user/.config/systemd/user/eva-d.service so Eva starts with this computer.
5. [already done] Eva will use the model server found on this computer: llama.cpp server (Qwen3.5-9B at http://127.0.0.1:8081/v1).
6. [will do]      Eva will check this computer's health with eva-doctor and report anything that needs attention.
Safety level: Safe — Eva asks first. (change it later with `eva level`)
```

At a terminal (without `--yes`), setup first asks how much Eva may do on this computer without asking, with the three [safety levels](safety.md#the-safety-level) explained in two lines each; Enter keeps Safe (or the level chosen before). `--level` answers it for scripts. With `--yes` and no `--level`, setup keeps the level already chosen on this computer, or Safe when none was ever chosen. Choosing Turbo asks you to type `turbo`; `--yes --level turbo` is refused with the advice to run `eva level turbo` afterwards.

`--server` sets this computer up as a server you use from the browser on another computer. After the steps above it writes `[server].bind = "0.0.0.0:<port>"` to `eva.toml` (the same change as [`eva serve lan --apply`](#eva-serve)), restarts Eva, waits until it answers (about 30 seconds at most), and then does what [`eva connect`](#eva-connect) does: it prints a one-time link for each address this computer can be reached at and waits for the browser. See [Run Eva on a server](server.md).

- `--port <PORT>`: the port to listen on. Without it, the port already in `eva.toml` (`4310` unless that was taken when the file was made). `--port` is only accepted together with `--server`.
- The plan, and `--dry-run`, show a `Server:` line under the safety level: Eva will listen on every network address of this computer, anyone who can reach that port still needs the sign-in token or a one-time link, and plain `http://` on a home network is not encrypted. A dry run changes nothing.
- When another program or another copy of Eva already listens on the port, setup says so, changes nothing and exits with code `1`.
- On an install that already exists, setup keeps `eva.toml`, the sign-in token and the start-up unit as they are; `--server` then only changes the listening address, restarts Eva and prints a link.
- When this install has no start-up unit (for example a new install with `--no-autostart`), setup writes the listening address, restarts nothing, and prints the command that starts Eva followed by `eva connect`.
- `--json`: no link and no waiting for a browser. Setup writes the listening address, restarts Eva and waits until it answers; the document has a `server` part with `bind`, `port`, `applied`, `restarted`, `next_commands` and, when something stopped it, `problem`. It never contains the sign-in token. Without `--server` there is no `server` part.
- After the link is shown, the exit code is that of `eva connect`: `0` when a browser connected, `1` when the link ran out or stopped working, `130` after Ctrl-C.
- When Eva itself started the command (a worker, a chat command or a check), `--server` is refused with code `2` and nothing changes.

Example output (`eva setup --server --dry-run`, the lines after the safety level):

```text
Server: Eva will listen on every network address of this computer (0.0.0.0:4310), not only on the computer itself.
        Eva is restarted for that. Setup then prints a one-time link to open in the browser on your other computer.
        Anyone who can reach that port still needs the sign-in token or a one-time link. Plain http:// on a home network is not encrypted.
```

Example output (`eva setup token`):

```text
Sign-in token is stored at /tmp/eva-demo/eva-home/secrets.env (never printed). Run `eva setup token --copy` to put it on the clipboard.
```

Example output (`eva setup remove --dry-run`):

```text
Removal plan (dry run — no changes will be made):
1. [will do]      Disable and remove the systemd user unit at /home/user/.config/systemd/user/eva-d.service.
2. [already done] Keep the data folder at /tmp/eva-demo/eva-home, including its configuration file and sign-in token.
```

### `eva packs`

List, inspect, plan, set up, or remove use-case packs. See [Packs](packs.md) for details on the five packs, stopping and continuing downloads, and what `partly set up` means.

```sh
eva packs
eva packs list
eva packs show <ID>
eva packs plan <ID> [--without-local-model] [--download-own-model]
eva packs setup <ID> [--yes] [--without-local-model] [--download-own-model]
eva packs remove <ID> [--yes]
```

Example output (`eva packs` when no local model server is running yet, on a computer with 16 GiB GPU memory):

```text
Packs:
  paid-chat          not set up       no download        Just chat with models I already pay for
  private-chat       not set up       7.5 GB download    Private chat on this computer
  coding-helper      not set up       11.0 GB download   Coding helper
  research-reading   not set up       11.0 GB download   Research and reading
  recording-notes    not set up       7.5 GB download    Notes from recordings

Run `eva packs show <id>` for details or `eva packs setup <id>` to set one up.
```

When a local model server is already answering on this computer, `eva packs` shows `no download` for the local-model packs unless you plan or set up with `--download-own-model`.

### `eva service`

Start, stop, restart, inspect status, or print logs for Eva's background service. See [Setup and service](setup-and-service.md) for side-by-side installs and how `eva service status` reports another copy of Eva.

```sh
eva service status
eva service start
eva service stop
eva service restart
eva service logs [-n <LINES>] [-f]
```

Example output (`eva service status` when not running):

```text
Eva's background service is not answering at http://127.0.0.1:4310/app/.
Reason:         connection refused or timed out: Connection refused (os error 111)
Starts at login: no
Data folder:    /tmp/eva-demo/eva-home
```

### `eva open`

Open Eva's web interface in your default browser after checking `/api/health` on the address configured in `<EVA_HOME>/eva.toml` (default `127.0.0.1:4310`).

```sh
eva open
eva open --print
eva open --app
```

Example output (`eva open --print`):

```text
http://127.0.0.1:4310/app/
```

### `eva phone`

Connect the iPhone app to this computer: Eva shows a one-time code, you scan it with the phone. See [Connect the iPhone app](phone.md) for the ways the phone can reach the computer and a walk-through for a server reached over SSH.

```sh
eva phone [--url <https://…>]... [--name <name>] [--no-wait] [--no-qr]
eva phone status
eva phone forget <url>
```

- `eva phone`: make a code, list the addresses the phone will try, draw the code in the terminal, print the link, and wait until a phone connects or the code runs out (10 minutes). Ctrl-C stops waiting and cancels the code.
- `--url`: also offer this address (repeatable). Eva remembers it in `<EVA_HOME>/phone-addresses.json` and offers it next time. Plain `http://` is accepted only for home-network, VPN (`100.64.0.0/10`, `*.ts.net`), `.local` and loopback addresses; anything else must be `https://`.
- `--name`: the name the phone shows for this computer (defaults to the host name).
- `--no-wait`: print the code and exit.
- `--no-qr`: print the link only, for terminals that cannot draw the code.
- `status`: whether a code is waiting (and whether it waits for a phone or, after `eva connect`, for a browser), the last phone or browser that connected, and the saved addresses.
- `forget`: forget a saved address.

`eva phone` talks to the running `eva-d`; when Eva is not running it says so with the command that starts it. When the phone has no usable address, it prints the three ways to make the computer reachable and exits with code `2`.

Example output (`eva phone`, code shown as `<code>`):

```text
Scan this code with the Eva app on your iPhone.

The phone will try these addresses, in this order:
  Same network  http://192.168.1.20:4310
  VPN           http://100.101.102.103:4310
  Internet      https://eva.example.com

  (the code, drawn with block characters)

Or open this link on the phone:
eva://pair?v=1&name=studio&u=http%3A%2F%2F192.168.1.20%3A4310&u=...&code=<code>

This code works once and for 10 minutes.
Plain http:// on the home network is not encrypted. Use it only on a network you trust.
Waiting for the phone to connect (press Ctrl-C to stop)...
✓ iPhone is connected.
```

### `eva connect`

Connect a browser on another computer: Eva prints a one-time link, you open it in that browser and press **Connect this browser**. Nobody has to copy the sign-in token by hand. See [Run Eva on a server](server.md) for the whole walk-through.

```sh
eva connect [--url <https://…>]... [--no-wait]
```

- `eva connect`: make a one-time code, print one link per address this computer can be reached at (each ends in `#pair=` and the code), print the code by itself, and wait until a browser connects or the code runs out (10 minutes). Ctrl-C stops waiting and cancels the code.
- `--url`: also offer this address (repeatable). It is the same saved list `eva phone --url` uses, in `<EVA_HOME>/phone-addresses.json`, with the same rule: plain `http://` only for home-network, VPN (`100.64.0.0/10`, `*.ts.net`), `.local` and loopback addresses; anything else must be `https://`. `eva phone forget <url>` removes one.
- `--no-wait`: print the link and the code and exit.
- `--json`: print one JSON document (`code`, `links` with a `url` and a `kind` each, `expires_at`, `ttl_seconds`, `listening`) and exit without waiting. It never contains the sign-in token.

`eva connect` talks to the running `eva-d`; when Eva is not running it says so with the command that starts it. It uses the same one-time code as `eva phone`, and only one code waits at a time, so a new `eva connect` or `eva phone` replaces a code that is still waiting. The link and the code are not the sign-in token, but whoever opens the link or pastes the code first, within those 10 minutes, gets signed in. When Eva itself started the command (a worker, a chat command or a check), it refuses: handing out the sign-in needs a person at the computer.

When Eva listens only on the computer itself (`127.0.0.1`) and no address is saved, another computer cannot reach it; `eva connect` then says so, names the two commands that change it (`eva serve lan --apply`, `eva service restart`) and exits with code `2`. When Eva listens beyond the computer but finds no address for it, `eva connect` says that no address was found and prints only the code, to paste into the sign-in page at the address you normally use.

Example output (`eva connect`, code shown as `<code>`):

```text
Open one of these links in the browser on your other computer:

  Same network  http://192.168.1.20:4310/app/#pair=<code>
  VPN           http://100.64.0.10:4310/app/#pair=<code>

Or open Eva in that browser and paste this code into the sign-in box:
  <code>

The link and the code work once and for 10 minutes. Anyone who has them in that time can sign in.
Plain http:// on the home network is not encrypted. Use it only on a network you trust.
Waiting for the browser to connect (press Ctrl-C to stop)...
✓ Firefox on Linux is connected.
```

### `eva settings`

Show, set, or unset Eva's chat engine (`eva.toml`) and CLI harness model, provider, and web-reading settings (`settings.toml`).

The `web.*` settings apply to `eva chat`, `eva run` and `eva mcp serve`. Restart any running CLI MCP server after changing them. Eva Native and the daemon’s HTTP MCP server read `[web]` in `eva.toml`. See [Web reading](web-reading.md#connecting-a-page-reading-service).

Valid setting keys: `chat_engine`, `model.provider`, `vertex.project`, `vertex.location`, `vertex.model`, `vertex.thinking_level`, `vertex.thinking_room_tokens`, `web.reader_url`, `web.reader_key_env`, `web.allow_hosts`.

```sh
eva settings show
eva settings set <NAME> <VALUE>
eva settings unset <NAME>
```

Example output (`eva settings show` after a fresh `eva setup`):

```text
Settings file: /tmp/eva-demo/eva-home/settings.toml (not created yet)

chat_engine                  harness              (settings file)
model.provider               local                (default)
vertex.project               (not set)            (default)
vertex.location              global               (default)
vertex.model                 (not set)            (default)
vertex.thinking_level        (model default)      (default)
vertex.thinking_room_tokens  8192                 (default)
web.reader_url               (built-in reader)    (default)
web.reader_key_env           (not set)            (default)
web.allow_hosts              (none)               (default)
```

Example output (`eva settings set` and `eva settings unset`):

```text
Set chat_engine = classic in /tmp/eva-demo/eva-home/eva.toml.
Set chat_engine = harness in /tmp/eva-demo/eva-home/eva.toml.
Unset chat_engine in /tmp/eva-demo/eva-home/eva.toml (reverted to default).
```

Example output (`eva settings set web.reader_url http://127.0.0.1:3002`):

```text
Set web.reader_url = http://127.0.0.1:3002 in /tmp/eva-demo/eva-home/settings.toml.
This is for `eva chat` and `eva run`. Eva's own chat reads `[web]` in /tmp/eva-demo/eva-home/eva.toml.
```

---

## This computer

### `eva doctor`

Run independent health checks on this computer. Pass specific check group IDs to run a subset, or `--active` to include checks that may prompt for permission.

```sh
eva doctor [IDS...] [--active]
```

Example output:

```text
[ok]   Data folder          /tmp/eva-demo/eva-home · 14 GiB free
[ok]   Credential vault     Secret Service (not opened by this check)
[ok]   GPU                  Vulkan device: AMD Radeon RX 9070 XT (RADV GFX1201)
[ok]   OMP                  omp/19.4.1 at /home/user/.local/bin/omp
[ok]   Pi                   1.7.0 at /home/user/.local/bin/pi
[ok]   Claude Code          2.1.335 (Claude Code) at /home/user/.local/bin/claude
[ok]   Codex                codex-cli 0.173.0 at /home/user/.local/bin/codex
[skip] opencode             Not installed.
       fix: Install opencode from the opencode install page if you want to use it.
[ok]   Agent CLIs           5 of 6 installed.
[ok]   Git                  git version 2.56.1
[ok]   Model port           The port Eva would start a local model on (10532) is free.
[ok]   Page-crawling port   The page-crawling stack is running on port 3002.
[ok]   Docker               Docker and Compose v2 answer.
[ok]   SSH client           OpenSSH_10.2p1, OpenSSL 3.5.9 29 Sep 2026
[ok]   SSH key exchange     mlkem768x25519-sha256, sntrup761x25519-sha512 (OpenSSH_10.2p1, OpenSSL 3.5.9 29 Sep 2026)
[ok]   Proxy and loopback   No proxy is configured.
[ok]   Page reading         A page-reading service is answering on this computer at http://127.0.0.1:3002, but neither Eva's own chat (eva-d) nor `eva chat`/`eva run` is set to use it (pages are read with the built-in page reader). For Eva's own chat: add `reader_url = "http://127.0.0.1:3002"` under `[web]` in /tmp/eva-demo/eva-home/eva.toml, then restart Eva (`eva service restart`). For `eva chat` and `eva run`: eva settings set web.reader_url http://127.0.0.1:3002
[ok]   Chat engine          Using "harness" (from /tmp/eva-demo/eva-home/eva.toml).

[ok]   Safety level           Safe: Eva asks first.

Nothing is broken. All checks passed (19 ok, 0 warnings, 0 failed, 1 skipped).
```

At Turbo the `Safety level` row warns that workers can change or delete files without asking. Work sessions and Chat still follow their own approval rules.

The `Page reading` row covers two files: `settings.toml`, which `eva chat` and `eva run` read, and `[web]` in `eva.toml`, which Eva's own chat (`eva-d`) reads. In the example above neither file names a page-reading service, so the row says how to set one in each. When one or both do, the row says which program is set to use which service and whether it answers. See [Web reading](web-reading.md#connecting-a-page-reading-service).

### `eva level`

Show or change the [safety level](safety.md#the-safety-level): how much Eva may do on this computer without asking.

```sh
eva level
eva level safe|balanced|turbo [--confirm turbo]
```

- `eva level` shows the level, what it allows, what stops and asks, what it cannot promise, and the last changes.
- Raising works only here, at the computer. `eva level turbo` prints what Turbo means and asks you to type `turbo`. Without a terminal it is refused unless you pass `--confirm turbo`; `--yes` is never enough.
- Lowering works here and from the web app or the phone.

Example output (`eva level`, never set):

```text
Safety level: Safe — Eva asks first.
Workers plan, then wait for your go-ahead. They may read and edit files inside the project's own work copy, and run only the project's own checks. Nothing is deleted, pushed, installed or sent anywhere without your approval.

Without asking:
  - Read and edit files inside the project's work copy
  - Run the project's own checks
Stops and asks first:
  - Starting the work: the plan waits for your go-ahead
  - Any other command
  - Deleting, pushing, installing
  - Changing protected files
What this level cannot promise:
  - Workers that cannot be held to these rules are refused at this level.
  - Eva has no operating-system jail: a worker runs as your user account.
Factory levels allowed: guarded

Never set: Eva starts at Safe.

Change it at this computer: eva level safe | eva level balanced | eva level turbo
Lowering also works from the web app and the phone; raising only works here.
```

### `eva hardware`

Show this computer's processor, memory, GPUs, and selected compute backend.

```sh
eva hardware
```

Example output:

```text
Processor: AMD Ryzen 5 9600X 6-Core Processor (12 cores)
Memory:    30.88 GiB total, 10.19 GiB free
GPU:       AMD Radeon RX 9070/9070 XT/9070 GRE — 15.92 GiB (15.86 GiB free) (from sysfs)
Backend:   vulkan
```

### `eva engines`

Inspect, plan, install, or check updates for local model engines (`llama.cpp` builds matched to your graphics hardware).

```sh
eva engines
eva engines list
eva engines plan [--backend <BACKEND>]
eva engines install [--backend <BACKEND>] [-y|--yes]
eva engines check-updates [--backend <BACKEND>]
```

Example output (`eva engines`):

```text
Graphics:  AMD Radeon RX 9070 XT (RADV GFX1201) (amd)
Build:     Vulkan (llama.cpp b12633)
Why:       AMD GPU detected, so the Vulkan build is used.
Installed: not installed
Engines:   Auto, llama.cpp, Custom
```

### `eva machines`

Manage saved remote machines over SSH. See [Machines](machines.md) for the full pairing and post-quantum key exchange workflow.

```sh
eva machines
eva machines list
eva machines add <NAME> <TARGET> [--port <PORT>]
eva machines pair <NAME>
eva machines check <NAME>
eva machines require-pq <NAME> <on|off>
eva machines remove <NAME> [--yes]
eva machines forward <NAME> <REMOTE_PORT> [--local-port <LOCAL_PORT>] [--dry-run]
eva machines forwards
eva machines unforward <NAME> <REMOTE_PORT>
```

Example output when no machines are saved yet:

```text
No saved machines. Add one with: eva machines add <name> <user@host>
```

---

## Models

### `eva models`

List models in the built-in catalog, or download and verify one to disk with `eva models get`. Set `EVA_HUB_TOKEN` for gated models on the model hub.

```sh
eva models [--library <LIBRARY>] [--catalog <CATALOG>]
eva models list [--library <LIBRARY>] [--catalog <CATALOG>]
eva models get <ID> [--library <LIBRARY>] [--catalog <CATALOG>] [--hub <HUB>]
```

Example output (truncated; download sizes are in decimal `GB`):

```text
try-qwen3.5-4b           2.7 GB  needs 0 GiB (cuda/vulkan/cpu)             not on disk  (Qwen3.5-4B Q4_K_M)
metal-try-qwen3.5-4b     2.7 GB  needs 0 GiB (metal)                       not on disk  (Qwen3.5-4B Q4_K_M)
cpu-32-qwen3.5-9b        5.7 GB  needs 32 GiB (cpu)                        not on disk  (Qwen3.5-9B Q4_K_M)
gpu-8-qwen3.5-9b         5.7 GB  needs 8 GiB (cuda/vulkan)                 not on disk  (Qwen3.5-9B Q4_K_M)
gpu-12-qwen3.5-9b-q6     7.5 GB  needs 12 GiB (cuda/vulkan)                not on disk  (Qwen3.5-9B Q6_K)
gpu-16-qwen3.8-iq3      10.9 GB  needs 16 GiB (cuda/vulkan)                not on disk  (Qwen3.8-27B UD-IQ3_XXS)
...
```

### `eva endpoints`

Find running OpenAI-compatible model servers on loopback ports, or check one explicit address. Set `EVA_ENDPOINT_KEY` if the server requires an API key.

```sh
eva endpoints [ADDRESS] [--skip-port <PORT>]
```

Example output when a local server is running:

```text
http://127.0.0.1:8081/v1  llama.cpp server  models: Qwen3.5-9B  context: 65,536 tokens
```

### `eva recommend`

Recommend which local model from the built-in catalog fits this computer (or a hypothetical machine passed via `--ram-gib`, `--vram-gib`, `--backend`, `--free-vram-gib`, `--working-set-gib`, `--gpu-vendor`, `--engine`, or `--catalog`).

```sh
eva recommend [OPTIONS]
```

Example output:

```text
Detected: ram_gib = 30.88 GiB; backend = vulkan; vram_gib = 15.92 GiB; free_vram_gib = 15.86 GiB; gpu_vendor = amd
Given:    none
Assumed:  catalog = built-in (29 entries)
Backend:  vulkan (sized for vulkan)
Budget:   14.42 GiB usable of 15.92 GiB GPU memory (GPU memory minus the larger of 1.5 GiB and 8%)
Pick:     Qwen3.8-27B UD-IQ3_XXS (llama.cpp, 32,768 tokens context, fit: comfortable)
Reason:   Fits this GPU: it needs about 12.2 GiB at 32K context, and a model can use 14.4 of the 15.9 GiB of GPU memory here. A suggestion that has not been run on this hardware.
Alternatives:
  - Inkling 2 Mini UD-IQ3_XXS (llama.cpp, 16,384 tokens context, fit: comfortable)
  - Qwen3.5-9B Q6_K (llama.cpp, 32,768 tokens context, fit: comfortable)
```

### `eva serve`

Start, inspect, read logs for, or stop a managed local model server on `127.0.0.1` (default port `10532`).

```sh
eva serve [MODEL] [--port <PORT>] [--context <CONTEXT>] [--dry-run]
eva serve status
eva serve logs [--lines <LINES>]
eva serve stop
eva serve key [--copy]
eva serve lan [--port <PORT>] [--apply] [--generate-token] [--show-token]
```

- `eva serve`: start the managed local model server for `MODEL` (defaults to the best downloaded model). Pass `--dry-run` to print the full `llama-server` command line without starting anything.
- `status`: show whether the managed local model server is running.
- `logs`: print the trailing lines of the managed server log (default `--lines 40`).
- `stop`: stop the managed server started by `eva serve`.
- `key`: show the API key of the managed model server, or copy it to the clipboard with `--copy`.
- `lan`: let Eva's own daemon (`eva-d`, not the model server) listen on the home network, so a phone or another computer can reach it. Without `--apply` it is a dry run: it shows the current and proposed bind, the address a phone would use (`http://192.168.1.20:4310`) and whether a sign-in token is set, and changes nothing. `--apply` writes `[server].bind = "0.0.0.0:<port>"` to `<EVA_HOME>/eva.toml`. `--port` picks the port (default: the port already in `eva.toml`, else `4310`). Eva refuses to listen on the network without a sign-in token; `--generate-token` makes one in `<EVA_HOME>/secrets.env` (mode `0600`) when none is set. `--show-token` prints the token, which is hidden by default. Restart Eva afterwards (`eva service restart`). Then connect the phone with [`eva phone`](#eva-phone), or the browser on another computer with [`eva connect`](#eva-connect). [`eva setup --server`](#eva-setup) does all three for a browser in one command.

Example output (`eva serve lan` dry run):

```text
Dry run: no files were changed.
Current bind:  127.0.0.1:4310
Proposed bind: 0.0.0.0:4310
Phone URL:     http://192.168.1.20:4310
Sign-in token: configured (secrets.env)
To apply:      eva serve lan --port 4310 --apply
```

Example output (`eva serve status` when no server is running):

```text
Status:  not running
```

### `eva lanes`

The models Eva uses for chat, in the order she tries them. Eva asks the first model that is switched on; when it does not answer, she moves to the next one. See [Models and lanes](models-and-lanes.md) for what a model entry holds.

`eva lanes` has two kinds of commands.

**Commands that change Eva's settings file** (`<EVA_HOME>/eva.toml`). Eva reads that file when she starts, so restart Eva afterwards (`eva service restart`):

```sh
eva lanes                          # same as: eva lanes list
eva lanes list [--check]           # the models in the file, in the file's order
eva lanes add <NAME> --url <ADDRESS> --model <MODEL> [--key-env <VAR> | --key-from-vault]
eva lanes add <NAME> --service <SERVICE> --model <MODEL> [--key-env <VAR> | --key-from-vault]
eva lanes remove <NAME> [--yes]
eva lanes on <NAME>                # switch a model on in the file
eva lanes off <NAME>               # switch a model off in the file, without removing it
eva lanes move <NAME> --first      # move a model to the front of the file
eva lanes move <NAME> --after <OTHER>
```

- `list --check`: also ask each switched-on OpenAI-compatible model whether it answers.
- `add`: checks the address before saving unless you pass `--no-check`; `--save-anyway` saves even when the check fails. Only the name of the variable that holds the key is saved, never the key itself.

**Commands that change the order Eva uses now.** They talk to the Eva running on this computer and take effect from the next chat message: no restart, and the file is not changed. Your choice is kept when Eva restarts. A model that is switched off in the file stays off whatever you choose here.

```sh
eva lanes order                    # show the order Eva uses now, and which model answers first
eva lanes order <NAME> <NAME>...   # set the order; models you leave out follow in the file's order
eva lanes order --reset            # go back to the order in the file
eva lanes use <NAME>               # this model answers first from now on
eva lanes skip <NAME>              # leave this model out for now
eva lanes unskip <NAME>            # bring it back
```

Eva refuses a change that would leave no model switched on, a name that is not in the file, or a name given twice; nothing is changed then. When Eva is not running, these commands say so in one sentence and exit with code `2`. The web interface (Settings, "Models Eva uses, in order") and the iPhone app change the same order. `wb order` does the same from the Workbench command line.

Example output (`eva lanes use backup`):

```text
Backup model answers first from now on.
Models Eva uses, in order:
  1. Backup model (OpenAI-compatible server, demo-4b): answers first
     name: backup
  2. Local model (OpenAI-compatible server, demo-9b)
     name: local-gpu
  3. Spare model (OpenAI-compatible server, demo-1b): off in the file
     name: spare
This is your order, set on this computer on 2026-12-06 09:12. `eva lanes order --reset` goes back to the order in the settings file.
```

The `name:` line is the name to type in the commands above.

---

## Agents and chats

### `eva today`

Check what needs a decision and what is running on this computer. Today reads from the local Eva daemon. It never answers a question, grants permission, starts work or runs the commands it suggests.

```sh
eva today
eva today --json
```

The summary omits names, paths, prompts, logs and question text. Use `eva open` to review chat, approvals, runs and proofs, or `eva work` for pending Work requests.

After checking the daemon, the CLI reads two compact summaries with `GET /api/today` and `GET /api/today/details`. It adds up question counts across threads. If a summary is incomplete, the CLI keeps the available counts. It reads the older question, proof and custom routine lists only when `GET /api/today` returns HTTP 404.

| JSON fields | What they tell you |
|---|---|
| `chat_questions`, `pending_approvals`, `work_requests` | Individual chat questions, approval cards and requests in Work sessions. A waiting run can also have an approval card, so adding the counts can count one decision twice. |
| `live_sessions` | Live sessions by status from the daemon's list of up to 50 sessions. |
| `runs`, `runs_age_seconds` | Recent local runs by status and the age of the daemon's Workbench snapshot. |
| `proofs` | Results from the latest 20 proof records. Finishing a run alone does not establish that its changes were verified. |
| `custom_routines_enabled`, `routines` | The daemon's setting, routine counts and the earliest scheduled time among enabled routines. If the scheduler status is unknown, the counts reflect saved settings and `next_run_at` is `null`. A problem means the last run failed, was interrupted or was missed. |
| `next_commands` | Suggested commands for a closer look. |

An unreadable section shows `unavailable` (`null` in JSON). A count of `0` means Eva checked and found none. When `custom_routines_enabled` is `false`, Today shows `off`. A partial summary exits with code `0`. If Eva denies access, cannot be reached or returns no usable sections, the command exits with code `1` and prints a single JSON error when requested.

### Answer a Workbench request

Read `wb status RUN_ID --json`. For an input request or a plan review, use the full run ID and the exact `reply_revision` from the review.

```sh
wb reply "$run_id" --expected-reply-revision "$revision" -- "Keep the old names."
```

Put `-x` before `--` only when you want to proceed. A plain reply to a plan asks for a revision. Other workflows may continue work. If the revision is null, check the run on the host. A missing field means the worker predates this option.

Background success confirms the worker took the request. Check `wb status` for its outcome. Exit 3 means the run changed or cannot accept a reply. Exit 4 means receipt is uncertain. Check the latest activity before trying again.

A plain `wb reply` checks from the first lookup. It cannot tell which earlier version you reviewed. For completed, merged or stopped runs, a plain reply can start follow-up work. The web app only answers a waiting request.

### `eva run`

Run a single task using Eva's harness inside a workspace folder. Set `EVA_ENDPOINT_KEY` if the model server requires an API key.

```sh
eva run [OPTIONS] <TASK>
```

Key options (shared with `eva chat`):

- `--workspace <WORKSPACE>`: folder to work in (defaults to current folder).
- `--provider <local|vertex>`: model provider (overrides `settings.toml`).
- `--project <PROJECT>`, `--location <LOCATION>`, `--thinking <THINKING>`: Vertex AI options.
- `--server <SERVER>`, `--model <MODEL>`: explicit model server address and model name.
- `--allow <files|all>`: skip approval prompts for file edits (`files`, needs the Balanced [safety level](safety.md#the-safety-level)) or for everything (`all`, needs Turbo).
- `--continue` / `--session <SESSION>`: resume the latest session for this workspace or a specific saved/imported session ID.
- `--show-thinking`: show model thinking text when available.
- `--max-steps <N>`: maximum model steps in one turn (default `20`).
- `--no-web`: turn off web tools (`read_page`, `search_web`) for this run.
- `--kit <KIT>`: offer skills from this starter kit by ID (may be repeated).
- `--no-kits`: turn off starter-kit skills for this run.
- `--plugin <ACCOUNT>`: enable a saved plugin account for this run (may be repeated).
- `--plugins`: enable all saved plugin accounts for this run.
- `--allow-tool <ACCOUNT:TOOL>`: allow a plugin tool to run without asking for this run (may be repeated).

### `eva chat`

Start an interactive chat loop using Eva's harness. Accepts the same options as `eva run` without a `<TASK>` argument. When the model calls `ask_user`, `eva chat` renders numbered single- or multi-choice prompts directly in your terminal and sends your choices back to the turn; `update_todo` prints checklist progress inline.

```sh
eva chat [OPTIONS]
```

### `eva routines`

List, add, inspect, edit, run, stop, enable, disable, or remove scheduled routines on `eva-d`. See [Routines](routines.md) for schedule forms, unattended safety rules, and `[routines]` settings.

```sh
eva routines
eva routines list
eva routines add <SENTENCE> [--yes] [--name <NAME>] [--agent <AGENT>] [--daily <TIME> | --weekdays <TIME> | --every-hours <N> | --manual | --after-run <WHEN>] [--plugin <ACCOUNT>]
eva routines show <ID_OR_NAME>
eva routines edit <ID_OR_NAME> [--name <NAME>] [--prompt <TEXT>] [--agent <AGENT>] [--daily <TIME> | --weekdays <TIME> | --every-hours <N> | --manual | --after-run <WHEN>] [--plugin <ACCOUNT> | --no-plugins]
eva routines run <ID_OR_NAME> [--no-wait | --wait-secs <N>]
eva routines stop <ID_OR_NAME>
eva routines runs <ID_OR_NAME> [--limit <N>]
eva routines enable <ID_OR_NAME>
eva routines disable <ID_OR_NAME>
eva routines remove <ID_OR_NAME> [--yes]
```

- `list` (default): print a table with `Name`, `When`, `Next`, and `Last` columns (`off` when disabled, `-` when manual or after-run, `never` when never run).
- `add`: draft a routine from a plain-English sentence, confirm (unless `--yes`), and save it. `--daily` and `--weekdays` accept 24-hour or 12-hour times (such as `08:00`, `8:00`, `8`, `7.30`, `6:15 pm`, `6:15pm`, `12 am`, `12 pm`, or `7.30 a.m.`), and `--after-run` accepts `any`, `failed`, or `done`.
- `show`: print a routine's full configuration, prompt, last run summary, any after-run trigger line, and any refused steps.
- `edit`: change one or more fields on an existing routine and print the updated details (at least one change option is required; `--plugin` replaces existing plugins and conflicts with `--no-plugins`).
- `run`: start a routine now and wait `[routines].run_timeout_secs + 5` seconds from `eva.toml` (or `300` seconds if unset) for its result. Pass `--wait-secs <N>` to choose another wait limit, or `--no-wait` to return right away (`--wait-secs` and `--no-wait` cannot be combined).
- `stop`: stop a routine that is running right now.
- `runs`: list recent runs of a routine, newest first (default `--limit 20`), including any after-run trigger line and refused steps.
- `enable`: turn a routine's schedule on.
- `disable`: turn a routine's schedule off without removing it.
- `remove`: permanently delete a routine (asks for confirmation unless `--yes`).

Example (`eva routines add`):

```sh
eva routines add "Every weekday at 7:30, summarize tasks in demo-repo" --yes
```

```text
Understood:
  Name:     Summarize tasks in demo-repo (change with --name)
  Schedule: Every weekday at 07:30
  Agent:    eva
  Prompt:   Summarize tasks in demo-repo
Created routine 'Summarize tasks in demo-repo' (11111111-2222-3333-4444-555555555555) — Weekdays at 07:30.
```

Example (`eva routines list`):

```text
Name                          When               Next                 Last
Summarize tasks in demo-repo  Weekdays at 07:30  Mon, Dec 7 at 07:30  done
Explain failed runs           After a run fails  -                    done
```

For runs triggered by a finished Workbench run, `show` and `runs` print `Started after run <run_id> failed` or `Started after run <run_id> succeeded`. When a run had steps that were refused because nobody was there to approve them, `show`, `run`, and `runs` print them under `Not done because nobody was there to approve:`.

### `eva route`

Show or change who does the work when Eva starts a run (a coding task done by an agent on your server), and which agent Eva picks first. See [Who does the work](who-does-the-work.md).

```sh
eva route                          # show the route, Eva's first pick, and the agents installed
eva route default                  # Eva chooses the agent for each run
eva route agy-only                 # every run uses Antigravity with your Gemini subscription
eva route --first-pick <AGENT>     # the agent Eva picks first when she chooses (for example claude-cli)
eva route --first-pick file        # go back to the value in Eva's settings file
```

Changes take effect for the next run; no restart. `agy-only` is refused when Antigravity (`agy`) is not installed on the server, and `--first-pick` is refused when that agent is not installed; nothing is changed then. When Eva is not running, `eva route` says so in one sentence and exits with code `2`. A command started by Eva itself (for example by one of her workers) may show the route but not change it. `wb route` does the same from the Workbench command line.

Example output:

```text
Who does the work for new runs: Eva chooses (from the settings file).
Eva picks the agent for each task from the ones installed on your server.
Eva's first pick: Claude subscription (claude-cli), your choice.
Agents:
  Gemini on Vertex                   omp-gemini  not installed
  Claude subscription (omp)          omp-claude  not installed
  Codex (omp)                        omp-codex   not installed
  Claude subscription                claude-cli  installed
  Codex                              codex-cli   not installed
  Pi                                 pi          not installed
  Antigravity (Gemini subscription)  agy-cli     not installed
Change it with `eva route default`, `eva route agy-only` or `eva route --first-pick <agent>`.
```

### `eva project`

Add folders as projects that chats belong to, list them, switch them off or on, or remove them. A chat in a project works in that folder. See [Projects](projects.md).

```sh
eva project                       # same as: eva project list
eva project list
eva project add <FOLDER> [--name <NAME>] [--sandbox]
eva project sandbox <NAME-OR-ID> <on|off>
eva project hide <NAME-OR-ID>     # switch off: kept, folded away
eva project show <NAME-OR-ID>     # switch on again
eva project remove <NAME-OR-ID>   # the folder and the chats are kept
```

On the computer running Eva, `eva project add` can add an existing folder outside your home through the local Unix socket or Windows project pipe. On Windows you can also right-click the Eva tray icon and choose **Add project folder…**. See [Windows projects](projects.md#adding-a-folder-on-windows) for availability. Over HTTP, choose a folder inside your home. Eva always excludes the home folder itself, the root of a drive, and Eva's data folder and its parents and children. Identify a project by name (any letter case) or id.

Example output:

```text
Projects:
  web-app  (p_81215b, 4 chats)  /home/dev/code/web-app
Switched off (switch on with: eva project show <name>):
  API server  (p_672302, 1 chat)  /home/dev/code/api-server
Folders Eva already knows (add with: eva project add <folder>):
  /home/dev/code/notes-app  (an agent's folder)
```

```text
Removed the project API server. The folder /home/dev/code/api-server was not touched. Its 1 chat is kept, now without a project.
```

### `eva accounts`

Run these commands on the computer running Eva. Replace `PROFILE_ID` with the exact `vp_` ID from `eva accounts add` or `eva accounts list`. Each account has its own ID.

**Use an existing sign-in.** Link it once, then check it. For OMP, `--existing` links the default profile. To link a named OMP profile instead, use `eva accounts add --agent omp --name Research --profile research`.

```sh
eva accounts add --agent codex --name Studio --existing
eva accounts check PROFILE_ID
```

**Create a separate profile.** Omit both flags. Run `login` in an interactive terminal. The agent handles sign-in and Eva checks the result. For Codex device sign-in, use `eva accounts login PROFILE_ID --device`.

```sh
eva accounts add --agent codex --name Personal
eva accounts login PROFILE_ID
```

**Start Work.** Check that the account is ready. Use the matching agent and a registered project. If the project has Advisor enabled, open **Work → Start session** and turn it off there. For a project requiring an OS sandbox, keep **Agent default**.

```sh
eva accounts list
eva work start demo-repo --harness codex --connection PROFILE_ID --preset default --trust strict "Explain the tests"
```

Listing shows the last known status. Use `eva accounts list --json` for scripts. A failed `check` exits nonzero. If the sign-in changed, restore the original account before checking again. To use a different account, add a separate profile. To unlink a profile, finish its sessions and run `eva accounts remove PROFILE_ID --confirm`. The agent keeps its files and sign-in. See the [sign-in guide](agent-sign-ins.md) for platform and agent requirements.

### `eva work`, `eva session`, and `eva preset`

Start and control persistent daemon-owned interactive Work Sessions from your terminal (the CLI twin of **Work** in the web interface, replacing manual tmux tabs):

```sh
eva preset list                                     # list OMP presets, FreeHand connections, and OS sandbox status
eva preset add daily openrouter/vendor/model --thinking high
eva preset export setup.json                         # create a new file
eva preset import setup.json                         # preview without writing
eva preset import setup.json --apply                 # add reviewed choices
eva work                                            # show the Work hub (Needs you, projects, active sessions)
eva work connections [--json]                       # list saved accounts and host support
eva work start [PROJECT] [--harness omp|freehand|claude|codex|eva] \
  [--connection <ID|default>] [--preset <NAME|provider/model>] [--trust strict|ask|smart|experienced_engineer|turbo] \
  [--once] [--project-tools] [--saved-tools] [--advisor] [--worktree] [--attach] [PROMPT...]
eva session ls
eva session show <SESSION_ID>
eva session model <SESSION_ID> [--find <TEXT>]      # search the running OMP session's models
eva session model <SESSION_ID> <PROVIDER/MODEL>     # change its main model without sending a message
eva session attach <SESSION_ID>                     # stream live SSE events and type send/queue/steer/answer/allow/deny
eva session send <SESSION_ID> <TEXT>
eva session queue <SESSION_ID> <TEXT>
eva session steer <SESSION_ID> <TEXT>
eva session stop <SESSION_ID>                       # interrupt current turn
eva session resume <SESSION_ID>                     # resume the same conversation and account
eva session answer <SESSION_ID> <REQUEST_ID> <ANSWER>
eva session allow <SESSION_ID> <REQUEST_ID> [--session]
eva session deny <SESSION_ID> <REQUEST_ID>
eva session end <SESSION_ID>
```

In **Models**, search by preset, provider or model ID. Pick **Use in Chat** for a
draft or set a default for new OMP projects. **Transfer setup** uses the same
file as the CLI. Imports preserve existing presets. API model choices need a
matching provider and account name. Reconnect sign-ins and tools on the new
computer. Keys, permissions and installed software stay on the original machine.

Use `--project-tools` to run a Native session with project files, commands and
conversation history. Choose `--preset lane:ID` for a ready direct model or
`--preset agent-default` for a compatible Native default. It cannot run in an
OS sandbox or with the advisor. Check the [access options](work.md).

Use `eva work start PROJECT --connection default --preset NAME --saved-tools` for
the project's [OMP plugin list](work.md#choose-plugin-tools-for-omp-work).
Use `--connection ID` instead of `--connection default --preset NAME` for a shared
API or local model account. Eva rechecks access and pins the model for this session.

Add `--once` to try a different preset, account or access level without changing
the project's Quick start settings. The session keeps its history.

`eva work start PROJECT --yolo` is shorthand for `--trust turbo`. This requires Turbo
on the computer and saves Turbo for the project unless you add `--once`. Agent
permission checks still apply.

Use `eva work connections` to list [agent sign-ins](#eva-accounts) and OpenRouter Free accounts.
Agent sign-ins use the `vp_` prefix. For OpenRouter Free, copy the exact ID including
the `mc_` or `lane:` prefix. The list shows whether Models or the CLI manages that API connection.
For these API connections, **saved** means configured. Listing keeps the credential
vault closed. Eva checks the API account with OpenRouter before use.

```sh
eva work start demo-repo --harness omp --connection lane:demo "Explain the tests"
eva work start demo-repo --connection default
```

Omit `--connection` to reuse the project's saved account for the same agent. Use
`--connection default` to return to Agent default. An explicit selection requires a daemon
that supports accounts. Eva stops on a failed check without switching to another account.
The Work hub shows the saved account ID. Use `eva session show <SESSION_ID>` to check
which account a session uses.

OpenRouter connections require a supported OMP or FreeHand installation, the default preset,
Advisor off and a project without an OS sandbox. FreeHand runs commands without asking
and requires Turbo with `experienced_engineer`. Eva keeps your existing approval and
sandbox settings. Use Agent default for incompatible sessions or slash commands.

`--trust` sets how often Eva asks: `strict` (Ask for everything), `ask` (Ask for changes) or `experienced_engineer` (works on its own inside the project and asks only for risky steps). `ask` and `experienced_engineer` need the Balanced level. Left out, a session uses the project's saved profile, else `experienced_engineer` at Balanced and Turbo and `strict` at Safe. See [docs/safety.md](safety.md#work-session-policy-engine).

### `eva sessions`

List saved harness sessions (including sessions carried over from `eva import` or `eva history carry`).

```sh
eva sessions
eva sessions list
```

Example output when no sessions exist yet:

```text
No saved sessions.
```

### `eva history`

Read earlier sessions kept by other agent tools on this computer (`OMP`, `Pi`, `Claude Code`, `Codex`, `opencode`) strictly read-only. See [Bringing chats along](bringing-chats-along.md).

```sh
eva history [FOLDER] [--harness <NAME>] [--limit <N>]
eva history list [FOLDER] [--harness <NAME>] [--limit <N>]
eva history show <ID> [--folder <FOLDER>]
eva history resume <ID> [--folder <FOLDER>]
eva history carry <ID> [--folder <FOLDER>]
```

Example output when a folder has no earlier sessions:

```text
No earlier sessions found for /home/user/demo-repo.
```

### `eva import`

Import earlier conversations from user-downloaded ChatGPT or Claude data exports (`.zip` or `conversations.json`). See [Bringing chats along](bringing-chats-along.md).

```sh
eva import list <FILE> [--limit <N>] [--search <WORDS>]
eva import chat <FILE> <ID> [--workspace <FOLDER>]
eva import all <FILE> [--workspace <FOLDER>]
```

Example output (`eva import list` and `eva import chat` against a sample export):

```text
Detected Claude export (1 conversation total).
11111111-222  2026-01-15T10:15:00Z  2 messages    Planning a local model setup
```

```text
Carried over from Claude: "Planning a local model setup" -> carry-83729d7500356c6eb231ae21a308c3bc (3 messages)
Continue with: eva chat --session carry-83729d7500356c6eb231ae21a308c3bc
```

---

## Other

### `eva kits`

List, suggest, inspect, and plan project starter kits.

```sh
eva kits
eva kits list
eva kits suggest [FOLDER]
eva kits show <KIT>
eva kits plan <KIT> [FOLDER] [--harness <HARNESS>]
```

Example output (`eva kits`):

```text
general           For any codebase: run the real checks after every change, debug one step at a time and keep Git history clean.
web               For browser apps: run the dev server, check the page in a real browser, keep components consistent.
python-data       For scripts, packages and notebooks: work inside the project's environment, treat source data as read-only and keep results reproducible.
3d                For 3D scene and asset work: inspect before changing, script small repeatable steps and export with checked scale and axes.
research-writing  For reports, papers and notes: find and cite real sources, draft in passes and check every claim.
devops            For infrastructure and delivery code: plan and read before anything changes, keep secrets out of output and never apply unasked.
gamedev           For game projects: follow the engine's layout, leave serialised assets to the editor and test from the command line.
blank             Only a short AGENTS.md with the headings every agent reads. No skills and no tools.
```

### `eva plugins`

List saved plugin accounts, browse the plugin catalogue, inspect MCP tools, test readiness, switch accounts on or off per coding agent, manage per-account allowlists, and store account secrets in your operating system's credential vault (or owner-only `<EVA_HOME>/plugin-secrets.json` fallback on headless servers). See [Plugins](plugins.md).

```sh
eva plugins
eva plugins list
eva plugins catalogue [WORD]
eva plugins add <SERVICE> <ACCOUNT> [--field KEY=VALUE]
eva plugins remove <SERVICE> <ACCOUNT>
eva plugins tools <ACCOUNT>
eva plugins test <ACCOUNT>
eva plugins enable <ACCOUNT> <HARNESS>
eva plugins disable <ACCOUNT> <HARNESS>
eva plugins allow <ACCOUNT> [TOOLS...] [--read-only]
eva plugins disallow <ACCOUNT> [TOOLS...] [--all]
```

Example output (`eva plugins catalogue`, first entries):

```text
github               GitHub                                            Repositories, issues, pull requests and Actions through the MCP server GitHub hosts.
gitlab               GitLab                                            Projects, merge requests, issues and pipelines on gitlab.com or a GitLab you host.
linear               Linear                                            Issues, projects and comments in Linear through the MCP server Linear hosts.
...
```

### `eva freehand`

Set up or inspect Eva's built-in Microsoft FreeHand batteries (6 embedded skills, 5 slash commands, the `pre_bash` safety hook, and the Eva MCP server entry) in `$FREEHAND_HOME` (default `~/.freehand`), without touching `~/.freehand/auth.json`. See [Models and lanes](models-and-lanes.md#connected-agents-and-freehand).

```sh
eva freehand setup [--home <DIR>] [--stdio | --eva-url <URL>] [--with-hooks | --no-hooks] \
  [--local-base-url <URL>] [--local-model <MODEL>] [--context-window <TOKENS>] [--no-thinking] \
  [--trust <PATH>]...
eva freehand status [--home <DIR>]
eva freehand switch <CONNECTION_OR_PROVIDER> [--model <MODEL>]
eva freehand callback <LOOPBACK_CALLBACK_URL>
```

- `setup`: writes Eva's 6 skills (`eva-workspace`, `eva-plan-and-ask`, `eva-verify-and-ship`, `eva-context-hygiene`, `eva-plugins`, `eva-memory-practices`), 5 slash commands (`/plan`, `/verify`, `/eva-runs`, `/eva-sync`, `/eva-plugins`), merges `hooks.pre_bash` (`eva hook freehand-pre-bash`, unless `--no-hooks`) and `mcp_servers.eva` (`eva mcp serve` over stdio by default, or Streamable HTTP with `--eva-url <URL>` referencing `Bearer ${EVA_TOKEN}`), and optionally writes an isolated local OpenAI-compatible config to `<EVA_HOME>/freehand-local/config.json` when `--local-base-url` and `--local-model` are given.
- `status`: reports whether `freehand` is installed, its version and ACP support, sign-in and Google Vertex AI (gcloud ADC) readiness (by checking `config.json` and ADC file presence, never reading credentials), which connection is active, whether Eva switches to your ChatGPT plan when a limit is reached (`[freehand] switch_on_limit`, on by default), how many batteries are installed, configured MCP servers, and whether the `pre_bash` hook is active.
- `switch`: atomically switches the active FreeHand connection (e.g. `vertex`, `chatgpt`, `anthropic`, or a saved connection name) under `$FREEHAND_HOME/config.lock`, clears stale provider-specific keys so outgoing settings never bleed into the new provider, and invalidates stale saved ACP sessions. `chatgpt`, `openai` and `openai-responses` reuse FreeHand's own ChatGPT connection and set no model unless you pass `--model`, so FreeHand uses its own ChatGPT default. See [When Gemini reaches its limit](models-and-lanes.md#when-gemini-reaches-its-limit).
- `callback`: relays a strictly validated local loopback OAuth callback URL (`http://127.0.0.1:<port>/auth/callback?...`) to the running `freehand login --no-browser` listener on the server without logging or storing query parameters.

### `eva mcp`

For plan drafts alone, use `eva mcp planner` over standard input and output.
It exposes only `eva_work_plan`. Run `eva mcp planner --skill` to print the
companion guide. See [assistant setup](agent-workspaces.md#connect-hermes-openclaw-or-omp).

Serve Eva's workspace tools and connected plugins over MCP stdio (`eva mcp serve`) for FreeHand or any other local MCP client. Writes newline-delimited JSON-RPC 2.0 responses to stdout and diagnostics to stderr.

```sh
eva mcp serve [--workspace <DIR>] [--plugins <all|none|ID...>] [--read-only]
```

The full server includes `eva_work_plan`, project and run commands, memory, web, skills and federated app tools. Passing `--read-only` removes and refuses mutating tools. When talking to the daemon over Streamable HTTP, `POST /api/local/mcp` also provides question, checklist and file tools. See [Newer API](api-newer.md#eva-mcp-server).

### `eva hook`

Run fast safety checks invoked by coding agent tool-call hooks.

```sh
eva hook freehand-pre-bash
```

Reads FreeHand's `pre_bash` JSON payload on standard input and enforces Eva's safety rules (such as blocking risky or disallowed shell actions according to the computer's safety level) before a bash command runs.

### `eva version`

Print the version of `eva`.

```sh
eva version
```

Example output:

```text
eva 0.24.1
```
