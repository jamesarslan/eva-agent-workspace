# Commands

Use `-h` or `--help` for flags. Use `--json` for one JSON document (`eva chat --local --json` prints one per event). The interactive `eva accounts login` command requires a terminal and refuses `--json`. Commands that ask a confirmation question exit with a failure code (`2`) when there is no terminal and you did not pass `--yes`.

Below is the top-level help from `eva --help` (run `eva help all` for every command), followed by reference sections grouped by area:

```text
Eva is a local-first personal AI assistant that runs models on your computer or remote machines.

Usage: eva [OPTIONS] [COMMAND | TASK]

Start:
  eva                Talk with Eva in this folder
  eva "TASK"         Send this at once
  eva -c             Go on with the last chat of this folder
  eva -r             Choose an earlier chat
  eva -p "TASK"      Do it without a screen
  eva -m MODEL       Use this model
  eva --preset NAME  Use a Native model preset
  eva --no-workers   Work alone
  eva --ask WHEN     Choose when Eva asks (smart, edits, changes, everything)
  eva --yolo         Full access for this start
  eva --add-dir DIR  Open another folder too

Chat (start here):
  chat        Talk with Eva in this folder. eva alone does the same
  home        Look at everything at once: work, questions and earlier chats
  agents      List your agents, show one, or chat with it
  sessions    List chats and Work sessions, the newest first
  resume      Go on with an earlier chat or Work session
  stop        End a conversation working in the background
  today       Check pending requests, live sessions, recent runs, proofs, and routines
  overview    List the agents, routines and live sessions of this Eva
  try         Try Eva locally with fresh data and no installation
  setup       Set up Eva on this computer, remove it, or copy the sign-in token
  open        Open Eva's web interface in your default browser
  messaging   Connect Telegram or WhatsApp Business to a private agent chat
  phone       Connect the iPhone app to this computer
  connect     Connect a browser on another computer
  voice       Set up speaking into the message box, and measure it
  doctor      Run health checks on this computer
  level       Show or change how much Eva may do on this computer without asking
  native      Save and choose primary and worker models for Eva Native
  judge       Show or choose the judge, a small second model for commands in Smart
  trust       Show or say whether you trust a folder and the programs it brings
  templates   Browse starter templates for chat, work, and code factories

More (work and automation):
  work        Start, follow, answer or stop Work sessions in a project
  accounts    Manage local agent sign-ins for Chat and Work
  session     Older name for the session commands of eva work
  preset      List or add model presets, export or import your setup
  packs       List, inspect, plan, set up, or remove use-case packs
  plugins     List plugin services and manage saved accounts
  batteries   Show what Eva can use here, and get, try or remove it in one step
  sculta      Build and check a local 3D model and render a preview
  freehand    Set up or check Microsoft FreeHand skills, safety hooks, and Eva tools
  mcp         Add tool servers (MCP), or give Eva's tools to another program
  project     Add folders as projects that chats belong to; list, switch off, or remove them
  routines    List, add, run, enable, disable, or remove scheduled routines
  route       Show or change who does the work for new runs, and Eva's first pick
  run         Do one task without a screen
  factory     Manage saved code factories and run tasks through wb
  machines    Manage saved computers over SSH
  look        Inspect a code folder read-only and propose how to check changes
  kits        List, suggest, inspect, and plan starter kits for a project folder
  history     Read earlier sessions kept by other agent tools on this computer
  import      Import earlier conversations from ChatGPT or Claude data exports

Build (tune and manage):
  login       Sign in to a plan or a service, or see what is ready
  logout      Sign out of a plan or a service
  chatgpt     Sign in to ChatGPT with Eva's own sign-in, see its models, or sign out
  usage       Show how much of each plan is left, and tokens and worth by model and account
  lanes       List, add, enable, disable, reorder, or remove models; change the order Eva uses now
  serve       Start, inspect, read logs for, or stop a local model server
  service     Start, stop, restart, or inspect Eva's background service
  settings    Show, set, or unset Eva's model and provider settings
  models      List models in the built-in catalog, or fetch one to disk
  endpoints   Find running model servers on this computer, or check one address
  recommend   Recommend what local model this computer can run
  engines     Inspect, plan, install, or check updates for local model engines
  hardware    Show this computer's processor, memory, and GPUs
  update      Update Eva or show upgrade steps. Use --check to only check
  shortcut    Create, preview, or remove a desktop shortcut for Eva
  hook        Run fast safety checks for coding agent tool calls
  version     Print the version of eva
  help        Print this message or the help of the given subcommand(s)

Run 'eva help all' for the complete command reference.

Options:
      --json     Print one JSON document and nothing else
  -h, --help     Print help
  -V, --version  Print version
```

---

## Setup

### `eva setup`

Set up Eva on this computer, remove it, or copy the sign-in token. See [Setup and service](setup-and-service.md) for the full walk-through.

```sh
eva setup --dry-run
eva setup [--yes] [--no-autostart] [--pack <PACK>] [--level <safe|balanced|turbo>] [--batteries <manual|balanced|all>]
eva setup --server [--port <PORT>] [--yes] [--dry-run] [--no-autostart]
eva setup token [--copy]
eva setup remove [--dry-run] [--yes] [--delete-data]
```

Use `eva setup --dry-run --batteries balanced` to preview optional downloads. The [battery choices](#eva-batteries) are independent of the safety level. Enter keeps **Manual**, and `--yes` alone installs no optional tools. With an explicit profile, `--json` includes the plan and any installation results under `batteries`.

Example output (`eva setup --dry-run` against a temporary `EVA_HOME`):

```text
Setup plan (dry run — no changes will be made):
1. [already done] The data folder is private to you (/tmp/eva-demo/eva-home).
2. [will do]      Eva will write her settings to /tmp/eva-demo/eva-home/eva.toml (listening on 127.0.0.1:4310) with the model server found here (llama.cpp server: Qwen3.5-9B).
3. [will do]      Eva will create a random sign-in token at /tmp/eva-demo/eva-home/secrets.env, private to you (mode 600).
4. [will do]      Eva will install and enable the systemd user unit at /home/user/.config/systemd/user/eva-d.service so Eva starts with this computer.
5. [note]         Eva will use the model server found on this computer: llama.cpp server (Qwen3.5-9B at http://127.0.0.1:8081/v1).
6. [will do]      Eva will check this computer and say what needs attention.
Safety level: Balanced — Eva works, and stops at risky steps. (change it later with `eva level`)
```

At a terminal (without `--yes`), setup first asks how much Eva may do on this computer without asking, with the three [safety levels](safety.md#the-safety-level) explained in two lines each; Choose with Up and Down or a number; Enter takes Balanced on a new install, else the level chosen before. `--level` answers it for scripts. With `--yes` and no `--level`, setup keeps the level already chosen on this computer, or takes Balanced on a new install and Safe where Eva was used before. Choosing Turbo asks you to type `turbo`; `--yes --level turbo` is refused with the advice to run `eva level turbo` afterwards.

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
Eva is not running at http://127.0.0.1:4310/app/.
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

### `eva messaging`

Set up a private text conversation with an agent. Open Eva on this computer first. See the [messaging guide](messaging.md) for what the agent can see and how to verify the sender.

```text
eva messaging                         # list connections and setup choices
eva messaging status --json           # status without labels, tokens or pairing links
eva messaging telegram                # pair a new bot or link an existing bot
eva messaging whatsapp                # set up WhatsApp Business Cloud API
eva messaging pair <id>               # continue setup for this connection
eva messaging projects <id>           # edit project access and progress sharing
eva messaging disconnect <id>         # review and remove access
```

Use the connection ID shown by `eva messaging`. Changes require an interactive owner terminal. Enter tokens at the hidden prompts. Keep the terminal and pairing link private.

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

When Eva listens only on the computer itself (`127.0.0.1`) and no address is saved, another computer cannot reach it; `eva connect` then says so, points to `eva open` for this computer and to `eva serve lan --apply` and `eva service restart` for another computer, and exits with code `2`. When Eva listens beyond the computer but finds no address for it, `eva connect` says that no address was found and prints only the code, to paste into the sign-in page at the address you normally use.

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

### `eva voice`

Speaking into the message box: whether it works, its setup, your languages, and how fast and how right it is. What does the work is described in [What writes down your speech](voice-engines.md).

```sh
eva voice
eva voice setup [--yes]
eva voice languages [CODES]...
eva voice try <FILE.wav> [--languages <CODES>]
eva voice measure <LIST.tsv> [--languages <CODES>]
```

- `eva voice`: whether Eva can write down speech, on which computer, and what is missing.
- `eva voice setup`: download what is missing, after a question that names the size (`--yes` skips the question). On a Mac with Apple's own chip this is also the engine that hears English better, unless you chose languages without English. It goes on in Eva when you stop the command, and an unfinished download goes on where it stopped. When Eva itself started the command, it refuses: installing a program needs a person at the computer.
- `eva voice languages en sv`: choose one to five languages that you speak. Without codes it shows your choice and every language it knows. With one language Eva is faster and makes fewer mistakes.
- `eva voice try`: send a WAV file through the same routes as a page, at the pace of speech, and print the text and both times. It uses no microphone.
- `eva voice measure`: the same for many files. Each line of the list has a file (relative to the list), a tab, its language, a tab and the spoken text. It prints, for each language, the usual (middle) and the worst time to the first words and to the text, the wrong, missing and extra words of 100 spoken ones, and how many recordings were taken for another language. A number written as a digit counts as wrong when the list spells it out. `--languages en,sv` lets Eva choose between several languages for every recording.
- `--json`: one JSON document. For `measure` it also has every recording with what was heard.

### Hosted Kitesurf for public pages

Native Chat, bots, ordinary routines, Work, the CLI and Eva’s web MCP tools
use the same `read_page` reader. To render public pages with Cloudflare’s
[Kitesurf](https://developers.cloudflare.com/browser-run/kitesurf/), choose one
of these options on the computer running Eva.

- For Browser Run, set `EVA_KITESURF_ACCOUNT_ID` and `EVA_KITESURF_API_TOKEN`
  in the service environment or together in the owner-only `secrets.env` in
  Eva’s data folder (mode 0600 on Unix). Give the token only Browser Run
  Edit on the selected account. The hosted Markdown request uses
  `browser=kitesurf`. It keeps the original address as the source.
- For your own hosted Worker, set `EVA_KITESURF_URL` to its HTTPS origin
  and set `EVA_KITESURF_CLIENT_ID` and `EVA_KITESURF_CLIENT_SECRET` in the
  service environment. Protect the Worker with Cloudflare Access. Eva opens
  a fresh page through `/devtools/page/kitesurf` and reads its rendered text.
  Keep private network access disabled at the Worker.

Restart the service after environment changes. Settings → Web search shows
when hosted reading is configured. To turn it off, remove the chosen settings.
Cloudflare receives the public address, including any query string, and usage
may incur charges. Keep private links and signed-in work in the local browser.
The hosted reader takes precedence over Firecrawl for public page reads and
reports failures without retrying through another provider. Search sources,
local browser checks and Chrome profiles are unchanged. Free-search routines
do not contact Kitesurf.

![Web search settings identify the hosted page reader](images/kitesurf-search.png)

### `eva settings`

Show, set, or unset Eva's chat engine (`eva.toml`) and CLI harness model, provider, and web-reading settings (`settings.toml`).

`web.search` and `web.searxng_url` apply everywhere, Chat and Work included, from the next message; they are the same choice as **Settings → Web search**. The other `web.*` settings apply to `eva chat`, `eva run` and `eva mcp serve`. Restart any running CLI MCP server after changing them. Eva Native and the daemon’s HTTP MCP server read those from `[web]` in `eva.toml`. See [Web reading](web-reading.md#connecting-a-page-reading-service).

Valid setting keys: `chat_engine`, `model.provider`, `local.thinking_level`, `vertex.project`, `vertex.location`, `vertex.model`, `vertex.thinking_level`, `vertex.thinking_room_tokens`, `web.reader_url`, `web.reader_key_env`, `web.allow_hosts`, `web.search`, `web.searxng_url`, `chats.put_away_after`, the `terminal.*` settings [below](#how-eva-looks-in-the-terminal), `full_access.*` ([full access](safety.md#full-access-no-question-at-all)) and `programs.*` ([programs of your own](#programs-of-your-own)). `vertex.thinking_level` takes `low`, `medium`, `high`, `xhigh`, `max` or an empty value. `local.thinking_level` is for `eva run` and `eva chat --local` with a model on your own server. It takes the same levels, or `default` for the model’s own. `vertex.thinking_room_tokens` limits thinking: a request then allows `4,096` tokens for the answer and this many more. If you do not set it, the Gemini models Eva knows may write up to `65,536` tokens; the default counts for other models. See [Effort levels](models-and-lanes.md#effort-levels).

```sh
eva settings
eva settings set <NAME> <VALUE>
eva settings unset <NAME>
```

Example output (`eva settings`, the short form of `eva settings show`, after a fresh `eva setup`):

```text
Settings file: /tmp/eva-demo/eva-home/settings.toml (not created yet)

chat_engine                  harness              (settings file)
model.provider               local                (default)
local.thinking_level         (high, or the nearest lower level the server takes) (default)
vertex.project               (not set)            (default)
vertex.location              global               (default)
vertex.model                 (not set)            (default)
vertex.thinking_level        high                 (default)
vertex.thinking_room_tokens  8192                 (default)
web.reader_url               (built-in reader)    (default)
web.reader_key_env           (not set)            (default)
web.allow_hosts              (none)               (default)
web.search                   auto                 (default)
web.searxng_url              (not set)            (default)
chats.put_away_after         14 days              (default)
full_access.understood       no                   (default)
full_access.always           no                   (default)
full_access.folders          (none)               (default)
programs.before_step         (none)               (default)
programs.after_step          (none)               (default)
programs.when_done           (none)               (default)
programs.status_line         (none)               (default)
terminal.theme               auto                 (default)
terminal.motion              auto                 (default)
terminal.screen_reader       off                  (default)
terminal.art                 on                   (default)
terminal.signs               auto                 (default)
terminal.title               on                   (default)
terminal.notify              on                   (default)
terminal.thinking            off                  (default)
terminal.diff_rows           12                   (default)
terminal.charts              on                   (default)
terminal.chat_names          on                   (default)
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

#### How Eva looks in the terminal

These settings are for `eva`, `eva chat`, `eva work attach`, `eva run` and `eva setup`. They count from the next start.

| Setting | Values | What it does |
|---|---|---|
| `terminal.theme` | `auto`, `night`, `paper`, `ember`, `strong`, `terminal`, or a theme of your own | The colours. `auto` takes `night` on a dark window and `paper` on a light one. When the terminal does not say which it is, `terminal` uses the colours that your terminal has. `strong` has the highest contrast |
| `terminal.motion` | `auto`, `on`, `off` | The moving dot while Eva works. With `off` nothing moves and seconds count in steps of ten. In tmux and screen the dot moves twice a second. `auto` also turns motion off when `NO_COLOR` or `CI` is set, or when the connection is slow |
| `terminal.screen_reader` | `on`, `off` | Nothing is drawn twice: each state is one printed row, and a question takes a number and Enter |
| `terminal.art` | `on`, `off` | The large picture at the very first start on this computer. In a small window the small mark stands there anyway |
| `terminal.signs` | `auto`, `ascii` | Only plain letters and signs instead of `●`, `✓` and the like |
| `terminal.title` | `on`, `off` | The title of the window says what Eva does and names the chat once it has a name. The old title comes back at the end |
| `terminal.notify` | `on`, `off` | A notice from the terminal when Eva needs you or is done, in `eva` and `eva chat` |
| `terminal.thinking` | `on`, `off` | Show what the model thinks, when it tells |
| `terminal.diff_rows` | `0` to `200` (default `12`) | How many lines of a file change stand below its step |
| `terminal.charts` | `on`, `off` | Draw small charts under suitable tables. Monthly revenue and expenses in USD share a scale. Product prices and stock counts with different unit labels get separate scales. |
| `terminal.chat_names` | `on`, `off` | Give a folder chat a short name by itself after the first answer |

`EVA_MOTION=off` and `EVA_SCREEN_READER=1` do the same for one start. `NO_COLOR` takes the colours away and keeps bold and dim. `EVA_PAINT=plain` is for a terminal that shows rows in the wrong place: Eva then writes simpler, and more.

A theme of your own is a file `themes/<NAME>.toml` in Eva's data folder. It names a theme to begin with and the colours that are different, as `"#rrggbb"` or as a number from 0 to 255 of the terminal's palette:

```toml
# <EVA_HOME>/themes/harbour.toml, chosen with: eva settings set terminal.theme harbour
base = "night"
accent = "#7AA2F7"
warn = 214
```

The colours are `accent`, `ok`, `warn`, `bad`, `code`, `dim`, `faint`, `add`, `del`, `add_back`, `del_back`, `subheading`, `bold`, `keyword` and `number`. A mistake is named with its line, and Eva keeps the usual colours.

---

## This computer

### `eva doctor`

Run independent health checks on this computer. Pass specific check group IDs to run a subset, or `--active` to include checks that may prompt for permission.

```sh
eva doctor [IDS...] [--active] [--fix] [--dry-run]
```

`--fix` repairs what Eva can repair safely and then checks again. `--dry-run` shows what `--fix` would do and changes nothing. Each result is `repaired`, `skipped` or `failed`, with the reason (`planned` in a dry run). See [What Eva repairs](safety.md#what-eva-repairs) for the list.

```sh
eva doctor settings-file --dry-run
eva doctor settings-file --fix
```

With `--json`, `--fix` and `--dry-run` add a `repairs` list to the output. The exit code is `1` while a check still fails or when a repair failed.

Example output:

```text
[ok]   Data folder          /tmp/eva-demo/eva-home · 14 GiB free
[ok]   Credential vault     Secret Service (not opened by this check)
[ok]   GPU                  Vulkan device: AMD Radeon RX 9070 XT (RADV GFX1201)
[ok]   OMP                  omp/19.4.1 at /home/user/.local/bin/omp
[ok]   Pi                   1.7.0 at /home/user/.local/bin/pi
[ok]   Claude Code          2.1.335 (Claude Code) at /home/user/.local/bin/claude
[ok]   Codex                codex-cli 0.173.0 at /home/user/.local/bin/codex
[skip] Not installed        opencode
[ok]   Agent programs       5 of 6 installed.
[ok]   Git                  git version 2.56.1
[ok]   Model port           The port Eva would start a local model on (10532) is free.
[ok]   Firecrawl port       Firecrawl is running on port 3002.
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

When the default model of Chat, Work, or `eva` needs the Google Cloud sign-in, that sign-in has run out or is not saved, and no API key stands in for the same model, the `Google sign-in` check fails instead of warning so the summary counts it.

### `eva batteries`

Show what Eva can use on this computer, and get what is missing in one step. The [battery guide](batteries.md) helps you choose a tool for your task.

```sh
eva batteries                          # what is ready, missing, or needs a sign-in
eva batteries show                     # a short guide without live checks
eva batteries show documents           # example, setup and privacy for one tool
eva batteries show balanced            # look through the smaller set before installing
eva batteries install balanced         # search, page reading and everyday tools
eva batteries install all              # get everything that needs no sign-in
eva batteries install searxng          # set up a local search service in Docker
eva batteries install firecrawl        # build the local Rust page reader
eva batteries try searxng firecrawl    # check the JSON API and reader version
eva batteries install browser --yes    # only this one, without the question
eva batteries try                      # run live checks, including public websites and plugins
eva batteries remove all               # take away what this command brought
```

**Manual** leaves optional tools alone. **Balanced** covers `searxng`, `firecrawl`, `documents`, `code-search`, `memory`, `skills` and `mcp`. **All** also covers `browser`, `search`, `reading`, `pictures`, `video`, `sculta` and, in the full workspace, `computer-use` and `voice`. Choose a profile during setup or from `/plugins`. You can install or remove individual tools at any time.

- **SearXNG** needs a running local Docker Engine 28 or newer. Eva starts a pinned image from Docker Hub on a loopback port and checks its JSON API before saving the address. Automatic [web search](web-reading.md#web-search) tries SearXNG first and can fall back to other providers. Searches reach online engines. Eva preserves your existing address and provider choice, including `own` and `off`.
- **Firecrawl Local** needs Rust 1.89 or newer with Cargo and a C compiler on macOS or Linux (x86-64 or ARM64). Eva builds version 0.1.1 from crates.io, then connects a read-only account for Eva if one does not exist. Existing account and tool permissions stay in force. It reads a public URL on this computer and leaves your configured page-reading service alone. Connect **Context7** separately in Plugins for library documentation.

Eva previews downloads and known sizes before asking to proceed. Without a terminal, pass `--yes` to install. Profiles skip missing prerequisites and report them. A failed install or test exits with code 1. Use `--json` for the list or results.

Installation sends no public test query and fetches no sample page from the internet. Use `eva batteries try search` for a live query or `eva batteries try reading` for public pages. `eva batteries try searxng` checks the configured service with an empty query, and `eva batteries try firecrawl` checks the local version.

`remove` uses Eva’s installation records. It leaves manually added accounts and any reader they need in place. Removing SearXNG preserves an address you changed and keeps the Docker image. If you explicitly chose the removed SearXNG service first, search switches off until you choose another source.

Eva has no language servers, so none are in the list. `/plugins` and `/doctor` in a conversation show the same list.

### `eva sculta`

Use [Sculta](https://github.com/wrong-nebula/sculta/releases/tag/v0.5.1) to build a 3D model without opening a window. The optional battery downloads a separate command-line program (GPL-3.0-or-later). Eva checks the download and the installed program against the expected SHA-256 digests. After installation, the commands below work offline. If you ask a hosted model to write the scene, that chat still uses the network.

```sh
eva batteries install sculta
eva batteries try sculta
eva sculta spec
```

Save this as `tower.sculta` in the current folder.

```text
plinth = box(3,2,0.2,z0=0) | color(0.13,0.26,0.23)
tower = cyl(0.64,1.8,z0=0.2) | color(0.91,0.76,0.38)
roof = cone(0.83,0.08,1.06,z0=2) | color(0.67,0.12,0.06)
```

Run `eva sculta build tower.sculta`. Eva checks the scene, builds it with file access from the script disabled, renders a preview and inspects both exports. Expect `tower.glb`, `tower.obj` and `tower.png` next to the source. Check the preview and the reported dimensions against your design. This example measures 3 by 2 by 3.06.

Use a new name to keep earlier versions. Add `--replace` to replace the three outputs. Use `eva batteries remove sculta` to remove the engine and keep your scenes.

### `eva level`

Show or change the [safety level](safety.md#the-safety-level): how much Eva may do on this computer without asking.

```sh
eva level
eva level safe|balanced|turbo [--confirm turbo]
```

- `eva level` shows the level, what it allows, what stops and asks, what it cannot promise, and the last changes.
- With another data folder than the default one, set `EVA_HOME` so that the command changes that Eva. The hints in the web interface name it for you.
- Raising works only here, at the computer. `eva level turbo` prints what Turbo means and asks you to type `turbo`. Without a terminal it is refused unless you pass `--confirm turbo`; `--yes` is never enough.
- Lowering works here and from the web app or the phone.
- Raising is for a person. When one of Eva's agents started the command, Eva refuses it, and every other `eva` command that changes her; see [Only a person changes Eva](safety.md#only-a-person-changes-eva). Such a command asks the running Eva first. When she does not answer, it says so (not with `--json`) and waits up to 15 seconds. Lowering the level never waits.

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

Never set: Eva stays at Safe.

Change it at this computer: eva level safe | eva level balanced | eva level turbo
Lowering also works from the web app and the phone; raising only works here.
```

### `eva judge`

Show or choose the judge, a small second model that looks at commands in Smart. See [Smart and its judge](safety.md#smart-and-its-judge).

```sh
eva judge
eva judge auto|off|jev|gemini|flash-lite
eva judge own --help
eva judge private on|off
eva judge last [COUNT]
```

`auto` takes what your accounts allow: Gemini Decision (`gemini`, with Google Vertex AI via the Google Cloud sign-in or with OpenRouter — an API key of Google is not enough), and Muse Glimmer 1.5 30B when it does the work on a server of yours. `jev` and `flash-lite` (with a Gemini API key) are used only when you choose them. `private on` lets a hosted judge see your requests and commands also when the working model is one of your own. Only a person can change the judge.

### `eva trust`

Eva asks this by herself when you open a folder that brings programs. Here you see your answer, what changed since, or give another one: whether the hooks, MCP servers and other programs of a folder may run by themselves. See [Do you trust this folder?](safety.md#do-you-trust-this-folder). Without a folder it means the current one. Only a person can answer.

```sh
eva trust [show|yes|no|forget] [FOLDER]
eva trust list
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

Manage saved computers over SSH. See [Computers](machines.md) for the full pairing and post-quantum key exchange workflow.

```sh
eva machines
eva machines list
eva machines add <NAME> <TARGET> [--port <PORT>]
eva machines pair <NAME> [--yes]
eva machines connect-all [--yes]
eva machines check <NAME>
eva machines require-pq <NAME> <on|off>
eva machines remove <NAME> [--yes]
eva machines forward <NAME> <REMOTE_PORT> [--local-port <LOCAL_PORT>] [--dry-run]
eva machines forwards
eva machines unforward <NAME> <REMOTE_PORT>
eva machines open <NAME>
eva machines agents <NAME> [--screen <SESSION>]
eva machines free-work [on|off] [--also <publish|delete>]
eva machines copy-agent <AGENT> <NAME> [--from-there] [--yes]
```

Example output when no computers are saved yet:

```text
No saved computers. Add one with: eva machines add <name> <user@host>
```

`eva machines pair NAME` lets Eva sign in to a saved computer, or [repairs that](machines.md#sign-in-again). It uses what works already and asks once. When nothing works it shows one line, says on which computer and in which program to paste it, and goes on when it has worked. With `--json` it takes one step, asks nothing and prints `state`, `text` and what belongs to the step (`fingerprint`, `command`, `line`, `on`, `program`). It ends with 0 only when Eva is signed in.

`eva machines connect-all` shows which of your computers cannot sign in to each other yet, and [connects them](machines.md#connecting-all-your-computers-with-each-other) after one yes. `--json` without `--yes` only shows it. It ends with 0 only when every direction works.

`eva machines open NAME` shows the page **Computers** of this Eva in your browser. **Open its Eva** there opens [the whole Eva of that computer](machines.md#open-the-eva-of-another-computer). An agent cannot run this command.

`eva machines agents NAME` shows the address and system of that computer, who works there now, its newest five earlier sessions, its agents and its routines. When it does not answer, you see its last answer with its age. With `--json`, `overview`, `address`, `system`, `free_work` and `earlier_sessions` hold the same. `--screen` with a tmux session from the list, or an id from `--json`, prints what that agent's terminal shows now instead. It needs the terminal switched on in both Evas, and [hides the same lines](machines.md#who-works-there) as the page.

`eva machines free-work` says whether your other Evas may work on **this** computer without questions. `on` explains what that means and asks you for a yes, so it works only in a terminal and not for an agent. `--also publish` and `--also delete` take the question away for these two as well. `off` works at once. See [Working freely on another computer](safety.md#working-freely-on-another-computer).

---

## Models

### `eva models`

List models in the built-in catalog, or download and verify one to disk with `eva models get`. Set `EVA_HUB_TOKEN` for gated models on the model hub.

```sh
eva models [--all] [--library <LIBRARY>] [--catalog <CATALOG>]
eva models list [--all] [--library <LIBRARY>] [--catalog <CATALOG>]
eva models get <ID> [--library <LIBRARY>] [--catalog <CATALOG>] [--hub <HUB>]
```

The list has the files that fit this computer; `--all` adds the ones that need other hardware or more memory. `eva models menu` lists the models you can chat with.

Example output (truncated; download sizes are in decimal `GB`):

```text
Files to download that fit this computer:
  try-qwen3.5-4b           2.7 GB  needs 3.6 GiB (cuda/vulkan/cpu)           not on disk  (Qwen3.5-4B Q4_K_M)
  gpu-8-qwen3.5-9b         5.7 GB  needs 8.0 GiB (cuda/vulkan)               not on disk  (Qwen3.5-9B Q4_K_M)
  gpu-16-qwen3.8-iq3      10.9 GB  needs 16 GiB (cuda/vulkan)                not on disk  (Qwen3.8-27B UD-IQ3_XXS)
...
18 more need other hardware or more memory: eva models --all
Download one with eva models get ID. The models you can chat with: eva models menu
```

#### Measure a model server of your own

```sh
eva models tune [ADDRESS] [--model <MODEL>] [--speed <SPEED>]
eva models tune [ADDRESS] --look
```

`tune` measures for about a minute how many agents your server can serve at the same time, and how to set that number. It tries 1, 4, 8, 12 and up to 32 agents, and stops when they get too slow. Each one has a long text of its own, gets more to read at every step and writes a short answer, and two of them begin anew in between. Eva changes no setting. Without an address she takes the server that runs on this computer. A service in the internet is not measured.

- `--speed`: tokens per second that an agent should usually get. Without it 70, or half of what one agent alone gets when that is less.
- `--look`: only show what the server counts by itself, over five seconds: the requests at work and waiting, the speed of all together, how much of the prompts it still held in memory, and how often its memory was full. Sends no prompt. Only vLLM has such a page.

Example output:

```text
Measuring demo-model at http://127.0.0.1:8000/v1. This takes about a minute.
   1 agent   usually 176 tokens/s (slowest 176), 149 together, first word after 0.3 s
   4 agents  usually 105 tokens/s (slowest 96), 324 together, first word after 0.3 s
   8 agents  usually  77 tokens/s (slowest 64), 453 together, first word after 0.4 s
  12 agents  usually  58 tokens/s (slowest 38), 537 together, first word after 0.8 s

Good for about 9 agents at once. With more, most of them get less than 70 tokens per second.
Start the server with --max-num-seqs 9, and the others wait for their turn.
The server keeps 1,401,605 tokens of conversations in memory. With 9 agents that is about 155,000 for each, and what is longer may be read again.
```

See [Let several agents work on one server](local-models.md#8-let-several-agents-work-on-one-server).

#### The models of your accounts

The running Eva keeps one [menu of models](model-connections.md#choose-a-model) for Chat and Work. These commands show and change it:

```sh
eva models menu [SEARCH...] [--all]
eva models on <MODEL>... [--account <ACCOUNT>]
eva models off <MODEL>... [--account <ACCOUNT>]
eva models add <ACCOUNT> <MODEL> [--check]
eva models refresh [ACCOUNT]
eva models use <MODEL> [--account <ACCOUNT>] [--effort <LEVEL>] [--for chat|work|all]
```

- `menu`: list the models that Chat and Work offer, by account. `--all` also lists the ones that are switched off.
- `on`, `off`: bring models into the menu or leave them out. Chats that use one keep it.
- `add`: add a model that the account does not list. `--check` first sends one small request to the model and adds it only when it answers.
- `refresh`: ask the providers now which models they have.
- `use`: start new chats, new Work sessions or both with this model.

Name a model by its ID or its name. When more than one fits, Eva lists them and changes nothing.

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

**Choose a starting model for the terminal.** Run `eva lanes list` to see the IDs of your configured models. Use the ID of an enabled lane. This choice takes effect in new terminal chats. It leaves the running service, saved conversations and the order used for background work alone.

```sh
eva lanes default                 # show the default and the lane used in this folder
eva lanes default desk            # use the enabled lane with ID desk in new folders
eva lanes default --clear         # return to the usual order
```

For interactive chats Eva uses your command option first, then a saved choice for this folder, then the terminal default. Use `/model` to change one folder. Clearing the terminal default restores the usual order, including your configured cloud provider. The setting for `eva run` stays the same. If the default lane disappears, Eva asks you to choose a model before using a different account. In `eva lanes default --json`, `available` means configured and enabled. Use `eva lanes list --check` for a live test.

The other commands control the service and its settings file.

**Commands that change Eva's settings file** (`<EVA_HOME>/eva.toml`). Eva reads that file when she starts, so restart Eva afterwards (`eva service restart`):

```sh
eva lanes                          # same as: eva lanes list
eva lanes list [--check]           # the models in the file, in the file's order
eva lanes add <NAME> --url <ADDRESS> --model <MODEL> [--key-env <VAR> | --key-from-vault | --key-file <PATH>]
eva lanes add <NAME> --service <SERVICE> [--model <MODEL>] [--key-env <VAR> | --key-from-vault | --key-file <PATH> | --credentials-file <PATH>]
eva lanes remove <NAME> [--yes]
eva lanes on <NAME>                # switch a model on in the file
eva lanes off <NAME>               # switch a model off in the file, without removing it
eva lanes move <NAME> --first      # move a model to the front of the file
eva lanes move <NAME> --after <OTHER>
```

- `list`: without a model in the settings file, it says what new chats start with, when Eva runs.
- `list`: a Google Vertex AI model shows its region; the project ID is only in `--json`.
- `list --check`: also ask each switched-on OpenAI-compatible model, and each Google Vertex AI model with an API key, whether it answers.
- `add`: `--service` knows `anthropic`, `openai`, `openrouter` and `vertex`; every other service needs `--url`. `vertex` needs no `--model`: it begins with `gemini-4-neon`, and the same key has Carbon and Hydrogen too. `--key-file PATH` saves `api_key_file` (one-line key file) and `--credentials-file PATH` saves `credentials_file` (Google service account JSON, Vertex only); Eva keeps only the path, reads the file when needed, and warns in one line if other users can read it. It checks the address (or key/service account, for `vertex`) before saving unless you pass `--no-check`; `--save-anyway` saves even when the check fails.

**Commands that change the order Eva uses now.** They talk to the Eva running on this computer and take effect from the next chat message: no restart, and the file is not changed. Your choice is kept when Eva restarts. A model that is switched off in the file stays off whatever you choose here.

```sh
eva lanes order                    # show what new chats start with, and what takes over
eva lanes order <NAME> <NAME>...   # set the order; models you leave out follow in the file's order
eva lanes order --reset            # go back to the order in the file
eva lanes use <NAME>               # make this model the default for chats
eva lanes skip <NAME>              # turn this model off for now
eva lanes unskip <NAME>            # use it again
```

Eva refuses a change that would leave no model switched on, a name that is not in the file, or a name given twice; nothing is changed then. When Eva is not running, these commands say so in one sentence and exit with code `2`. The Models page of the web interface and the iPhone app change the same order. `wb order` does the same from the Workbench command line.

Example output (`eva lanes use backup`):

```text
New chats start with Demo 4B. If it does not answer, the next one takes over.
Models Eva uses, in order:
  1. Demo 4B (OpenAI-compatible server, demo-4b): default for chats
     name: backup
  2. Demo 9B (OpenAI-compatible server, demo-9b)
     name: local-gpu
  3. Demo 1B (OpenAI-compatible server, demo-1b): not used anywhere
     name: spare
This is your order, set on this computer on 2026-12-06 09:12. `eva lanes order --reset` goes back to the order in the settings file.
```

Models have the names of the Models page. **Not used anywhere** is a model of the settings file that you turned off. A model of an account that you turned off **does not take over**. The `name:` line is the name to type in the commands above. To start new chats with a model of an account, use `eva models use <MODEL> --for chat`.

---

## Agents and chats

### `eva` by itself

Go to a folder and type `eva`. You can write at once, and Eva works in that folder. She needs nothing else running: the models are the ones that Eva is set up with, and those that answer on this computer.

```sh
eva                        # a new conversation in this folder
eva "repair the sum"       # the same, and the message goes at once
eva -c                     # go on with the last chat of this folder
eva -c "and add a test"    # go on, and send this
eva -r                     # choose an earlier chat; eva -r sum looks for that word
eva -m "demo 8b"           # with this model
eva --ask edits            # let Eva edit and test, then ask before other commands
eva --yolo                 # full access until you quit or type /ask
eva --add-dir ../library   # this folder is open too
eva -- stop                # one word as a message
```

- **A message or a command.** Several words are a message, so `eva why is the build slow` needs no quotes. One word that is no command is not sent, because it may be a typing mistake: Eva names the command that is near and how to send the word all the same. Words with an option go in quotes.
- **The start.** Eva draws the line first and then looks at the folder, the model and your chats. A model server that hangs or a folder with many files does not keep you waiting. What you type meanwhile stays, and a message that you send waits until the model answers.
- **The model.** Each folder keeps its last one. **Ctrl+X** or `/model` opens the list: models that Eva is set up with, those that answer on this computer, a ChatGPT plan through Codex, and services for which the environment holds a key. Type to find one, Left and Right change how long it thinks, Enter takes it. A level can stand behind the name: `/model carbon high`. **Another address** takes a server that is not in the list. A service with a key is asked for its models only when you choose it.
- **OpenRouter Nitro.** In `/model`, type `nitro` or paste a full name such as `demo/chat:nitro`. Eva offers this route for eligible models in your OpenRouter list. OpenRouter gives faster providers priority and may charge more. Eva keeps the suffix when you reopen the folder.
- **When the model does not answer**, your message comes back into the line and nothing was sent. Eva never takes another model by herself.
- **What runs without a question** depends on the [safety level](safety.md#in-eva-and-eva-chat-in-a-folder) and the folder. Use `--ask smart`, `--ask edits`, `--ask changes` or `--ask everything` to choose a mode for this start, even in a folder with saved full access. The same choices work with `eva -p`. A script that cannot ask will refuse the step. See [permission examples](why-she-asks.md#choose-a-mode-at-startup).
- **Your chats** are kept with the conversations of Eva Native, in `<EVA_HOME>/work-native`, from your first message on. Which model a folder used last is in `<EVA_HOME>/terminal/last.json`, without any key. A chat that is open elsewhere is not written by two: Eva offers a copy or a new conversation.
- **On the page** these chats are in **Work** while Eva runs, with what is said as it comes. [Chats of a terminal](work.md#chats-of-a-terminal) says when you can go on there.

In a pipe or a script, `eva "words"` works as [`eva run`](#eva-run) does, and `eva` alone prints the command list. The keys and the `/` commands are those of [`eva chat`](#eva-chat).

### `eva home`

`eva home` shows everything at once. It needs a running Eva. When there is none, you can start it or chat without it.

You can write at once: every letter goes into the message, and Enter sends it to Eva in a new chat. Above the message stand, from top to bottom:

- **Needs you**: chats and Work sessions that wait for an answer.
- **At work**: sessions, routines and runs that are under way.
- **Recent**: chats and Work sessions together, the newest first.
- **Agents** and **Projects**, one row each. The row opens when you choose one of them.

| Key | What it does |
|---|---|
| Up, Down | Choose a row while the message is empty |
| Enter | Send the message. With an empty message: open the row. A project offers a new chat, new Work and what was done there. |
| Esc | Clear the message |
| `/model` | Choose the model for new chats |
| `/web` | Open the web interface in your browser |
| `/quit`, Ctrl+C, Ctrl+D | Leave |

When an agent or a project is chosen, the message goes there, and the line says so: `Write to Scout`, `Write to Eva in demo-repo`. When you leave a chat or a Work session, you are back on the same row with the same model.

### `eva agents`

```sh
eva agents                # list the agents that are switched on
eva agents show NAME      # its model and what it is for
eva agents chat NAME      # the same as eva chat --agent NAME
```

These commands need a running Eva. Add `--json` to `list` or `show` for scripts.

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

### `eva overview`

List what this Eva has: its agents, its routines with the last result and next run, its live Work sessions, and how many things need you. It shows names, titles and states, without notes, routine requests or folder paths. A session without a title of its own is called after its first message.

```sh
eva overview
eva overview --json
```

`--json` prints one line in the format `eva-overview-2`. Lists stop at 100 agents, 200 routines and 100 sessions, and `left_out` says how many are missing. If Eva cannot answer, the line holds `problem` and `error`, and the exit code is `1`. Another Eva of yours reads this [over SSH](machines.md#another-eva-on-a-saved-computer).

### Answer a Workbench request

Read `wb status RUN_ID --json`. For an input request or a plan review, use the full run ID and the exact `reply_revision` from the review.

```sh
wb reply "$run_id" --expected-reply-revision "$revision" -- "Keep the old names."
```

Put `-x` before `--` only when you want to proceed. A plain reply to a plan asks for a revision. Other workflows may continue work. If the revision is null, check the run on the host. A missing field means the worker predates this option.

Background success confirms the worker took the request. Check `wb status` for its outcome. Exit 3 means the run changed or cannot accept a reply. Exit 4 means receipt is uncertain. Check the latest activity before trying again.

A plain `wb reply` checks from the first lookup. It cannot tell which earlier version you reviewed. For completed, merged or stopped runs, a plain reply can start follow-up work. The web app only answers a waiting request.

### `eva native`

A Native preset names the model that answers and, optionally, the model for its helpers.
Use the exact IDs of enabled model lanes in `eva.toml`, as shown by `eva lanes`.
For example, with lanes named `main` and `fast` you can save a preset and try it once.

```sh
eva native add coding --primary main --worker fast --role reviewer=main --tool read_file=fast
eva native list
eva --preset coding
eva run --preset coding "Review the parser and the formatter"
```

`eva native use coding` makes it the default on this computer. `eva native clear` unsets
the default and keeps all saved presets. `eva native remove coding` removes an inactive
preset. A preset leaves your permissions, plugins and workspace alone.

In Models → Native presets, expand Roles or Tools before saving. In the CLI repeat
`--role` for `planner`, `reviewer` or `researcher` and `--tool` for `list_dir`,
`read_file`, `search_files`, `read_page` or `search_web`. These choices appear on
delegated tasks. Each task can pick one specialist. A tool specialist gets only that
tool and cannot use it if the session does not provide it. Ordinary workers keep
their usual model. Direct calls stay with the main model. A planning pass in
`eva run` uses the planner when assigned.

To keep a whole preset on one bot, open **Agents → Native preset** on its
card, check the models and choose **Pin to agent**. Choose **Unpin** to return
to the computer default. The terminal uses the same running Eva. Replace
`demo-agent` with an exact agent ID or a unique name from `eva agents list`.

```sh
eva native pin demo-agent coding
eva native list
eva native unpin demo-agent
```

The pin applies to automatic Native chats and eligible routines. It stays in
place when the shared default changes. Choose Automatic for the agent’s main
model before pinning. An explicit model or account selection takes priority.
Copy models in the editor still copies only the main and worker models.
Private and free-search routines do not use specialist workers. Unpin a preset
from its agents before removing it.

Keep reviewer assignments under 2,400 bytes. A larger assignment returns a
request for shorter evidence before any worker starts. Each reviewer gets up
to three steps, three tool calls, 2,048 output tokens per model request and
90 seconds. A timeout leaves the review incomplete. The lead can still
verify the result or explain what it could not check.

![A saved Native preset assigns a reviewer and a file reader](images/native-role-preset.png)

A plain `eva run` works alone unless you request a team or select a Native
preset. Selecting a preset lets the main model assign independent checks to
read-only helpers. Helpers can make additional model calls. Pass `--no-workers`
to use only the main model.

With `eva run --preset coding --auto-plan "Repair the date parser"`, the primary
gets one short request with no tools before it can edit files or run commands.
It chooses whether to work alone or ask the preset's worker for one read-only
investigation. For a self-contained fix, the primary can start alone. For
unclear requirements it can ask a worker to check the interface or trace
which callers a change affects. The decision uses the text of the request. Attachments stay
with the primary. A worker receives the request with secrets filtered out.
Eva gives its report to the primary as advice for this turn only.

Look for `planning_decision` in the JSON result. An unclear or cut-off reply
means `fallback_solo`. A service error or safety refusal stops the run. For `plan`, look for
`eva-auto-plan` in the stream of tool events and check `helpers_started`
to see whether a worker started. If the filtered request exceeds 6,000 bytes,
the planner declines the task and the primary continues alone.
The decision costs one step. The worker's
requests count toward the same limit and leave the primary a step to answer.
Use at least four steps. Eva decides once, on the first turn of a new
foreground run. A failed check does not trigger a new decision.

To get a plan before any edits, use `eva run --preset coding --plan-first "Repair the date parser"`.
The preset's helper gets the text of the request and can inspect the project. It cannot
run commands, edit files or delegate. The primary gets the report as advice for this
run. The report stays out of the saved conversation. The helper uses up to five steps
and a final report from the first turn's budget. Choose at least three steps. Eva starts
no more helpers, even when a check fails. If the planner cannot return a report, the
primary can continue alone. Look for `eva-plan-first` in the stream of tool events.

Both planning options replace the usual team of helpers. Select just one.

#### Check behavior independently

To check a fix against a written rule, choose a separate configured model
lane, for example a Gemini lane named `independent`. In a disposable project, run

```sh
eva run --preset coding --auto-plan --allow files --sandbox-commands \
  --verify-with independent --verify-spec docs/rules.md "Fix the date parser"
```

Before edits, Eva sends the task and only the text files you name with
`--verify-spec` to that lane. You can omit the files or repeat the option
(up to 64 KiB including the request). Choose files you can share with that
provider. The test writer gets no tools, chat history, attachments or
proposed solution. This costs one extra model request outside the step
limit. A connection error stops the run before edits.

Eva first rejects scripts that succeed in an empty directory. This catches
some tests that supply their own implementation. It cannot prove a test is
correct. Eva runs the same accepted test before and after the change, each time
in a fresh copy under the offline command sandbox. Use a small project
(up to 128 MiB and 100,000 entries) without links or special files.
Eva leaves out `.git` and `.eva`. Each check gets up to 30 seconds or
your command limit, whichever is shorter.

A failure before and a pass afterward is evidence that the fix helped.
A pass both times cannot show that. A skipped test, setup error or unclear
output gives no verdict. A mismatch after an edit gives the primary one
chance to investigate with up to eight remaining steps. If you also
supply `--check`, your command decides the exit code and repair rounds.
Eva still reports the generated result separately. If a build pushes the project
over the copy limit, the generated test is inconclusive and your command still
runs in its sandbox. Without your own check,
an unresolved post-edit mismatch returns exit code 6, even after an
inconclusive retest.
Read the reported observation before trusting a generated test.

This option is for new foreground Native runs. It requires the command
sandbox and cannot be combined with `--no-workers`. In the event stream,
`last_cost_usd` gives the last reply's cost when the provider reports it.
At the investigation limit the planner gets a final request without tools.
For that reply to count as complete, the planner must identify a file and
symbol it saw together, propose a change and give a check and its expected
result. A partial report can still help. The primary should verify the plan.

For a new folder conversation or run, `--preset NAME` wins over the folder choice.
Otherwise an explicit model, a resumed conversation or the model chosen last in this
folder takes priority over the Native default. In those cases helpers use the same
model, even when the lane matches the default preset’s primary. A separate worker
receives its assignment and the project files it reads, so choose one you trust
with that information.

The terminal keeps both models until you change models or resume another chat.
Resuming a chat keeps the saved primary. To use a separate worker again, start
a new chat with the preset. A one-time `--preset` choice
does not change that default. Both lanes must allow reasoning. A read-only
worker keeps that limit even in a swarm. For a terminal session that can edit
files, choose a primary that allows edits.

### `eva run`

Run a single task using Eva's harness inside a workspace folder. Set `EVA_ENDPOINT_KEY` if the model server requires an API key.

```sh
eva run "Explain this folder"
git diff | eva run "Review this change"     # the piped text is added to the task
eva run --json "List the open TODOs" > result.json
eva run < task.md                           # the piped text is the task
eva run --check "cargo test" "Repair the date parser"
eva run --file plan.pdf --file door.png "Does the door fit the plan?"
eva run "What is this?" < door.png          # a picture, a PDF or a video from a pipe
```

**Which model answers.** `eva run` takes the model that you chose last in this folder with Ctrl+X or `/model`, as a new conversation does, and one line says which one. `--lane`, `--model`, `--server` and `--account` win, and `--continue` keeps the model of its conversation. When the chosen model does not answer, the run stops and says so. It also stops when you took that model away since then and only one at a service is left. With no other choice, Eva uses the active [Native preset](#eva-native), then your [model order](models-and-lanes.md) if no preset is active. If the chosen home model fails, Eva stops before sending work to a hosted service. At home is every server in your own network and every address that starts with `http://`; with `https://` and a public name Eva cannot tell.

When you resume with `--model` alone, Eva keeps the saved connection. If the saved lane is off, gone or points to a different server, choose a connection with `--lane` or `--server`. Changing servers leaves the original server’s key behind.

At a terminal you see the [steps and changes](#steps-changes-and-questions), the plan, the work line and the line at the end as in [`eva chat`](#eva-chat), only without a line to type in. Esc or Ctrl+C stops the run, and Ctrl+C twice leaves at once. When something is piped in, or with `TERM=dumb`, the run prints plain lines instead.

The answer goes to standard output. When standard output is not a terminal, the steps go to standard error, so a script gets the answer and nothing else, letter by letter as the model wrote it. At a terminal, and on standard error, control signs of a model or a tool are left out. When the model fails in the middle of an answer, the part that arrived goes to standard error too. Piped text may be 2 MB long. `eva run` waits until the pipe is closed. When a program left it open and nothing comes for five seconds, the run goes on without it and says so, as long as you gave a task and no shell joined another program to Eva, such as the first half of `make | eva run "Why?"`. To be sure that no run waits for it, close the input: `</dev/null`, or `<NUL` in `cmd` on Windows.

With `--file` a picture, a PDF, a video, a text or a Word, Excel or PowerPoint file goes along with the task, up to eight of them. When one cannot go along, the run says why, sends nothing and ends with exit code 2. A model that takes no pictures says so. Google models, and those of an Anthropic or OpenAI API key that take PDFs, get a PDF as it is. Other models get its text, which needs `pdftotext`. A video reaches a model as pictures, which needs `ffmpeg` (a Mac needs it only for WebM). The model opens files of the folder in the same way: pictures, PDFs, notebooks, Word, Excel, PowerPoint and OpenDocument files, and videos.

A command that the model runs has no terminal. A program that asks for a password there fails at once, and `git commit` without a message ends without opening an editor. When you stop Eva, close its terminal or send it `TERM`, the command and all it started are asked to end, and stopped after a second if they do not. On macOS and Linux they end too when Eva is stopped hard with `KILL`, and with JSON she ends her work when the program that read her output is gone. With `nohup`, `eva run` goes on without a terminal. When the model takes the same step with the same result 30 times in a row, the turn ends and says so.

The conversation is saved line by line. When the computer stops in the middle of a line, only that line is lost. When the disk is full or Eva's folder cannot be written, the run goes on, says that the chat is not saved, and saves all of it as soon as that works again.

With `--json` or `--output-format stream-json`, or without a terminal, Eva asks nobody and never waits for a yes. A step that needs one is refused, she goes on without it, and `refused` names it. Another agent can start her this way: see [Use Eva from another agent](use-eva-from-another-agent.md).

The model cannot ask you questions in `eva run`. Eva tells it so: it decides by itself, works until the task is done and checks the result. This note is not saved, so it is gone when you go on with `eva -c`.

With `--check "COMMAND"` your own command decides when the work is done. Eva runs it in the folder every time the model says it is finished:

- When it passes (exit code 0), the run is done.
- When it fails, the model gets the exit code and what the command printed (the start and the larger part of the end when that is long), in a message that is marked as written by Eva. Then it goes on in the same conversation.
- `--check-rounds <N>` says how often the check may run (default `3`). When it fails the last time, the run ends with exit code `6`.

**Offline project commands.** For a new foreground Native run, use a disposable
project copy without credentials. For example, from a Python project with its
dependencies already available to the system Python, run

```sh
eva run --allow files --sandbox-commands --check "python3 -m unittest discover" "Repair the date parser"
```

This grants the model permission to change files and run commands without asking
inside the copy. It requires at least Balanced access. It applies to the model's
commands and your independent `--check`, including retries. Both see the same
project files, so use a separate grader if you need tests the model cannot change.
A command can delete project files. Each command gets a fresh temporary home,
system tools and no network. Use `$TMPDIR` for temporary files. Programs that
write directly to `/tmp` can fail. The parent still contacts your chosen model
and can send it project text and command output.

Eva checks for a working sandbox before starting. Use macOS with `sandbox-exec`
or Linux with Bubblewrap and user namespaces. On macOS, programs can see
file metadata outside the project. This is a command sandbox, not a virtual
machine. Use a clean copy without links, special files, nested repositories
or local secrets. Git metadata is hidden. Package downloads, tools installed
only in your home and document conversion are unavailable. This mode turns
off web tools, plugins, memory and kits. Extra folders, custom step programs,
full access, background runs and resumed sessions are incompatible.

**Checks without the sandbox.** The check takes its command only from your command line, never from the folder or the model. By default it runs without asking and with your rights, also when it runs files that the model wrote, such as tests or a `Makefile`. It is a line for `sh`, or for `cmd` on Windows, where it cannot hold double quotes. It may run as long as `--command-timeout` says; after that it is stopped and counts as failed. A program that the check starts in the background and leaves behind keeps running, so stop it in the check itself. `--max-steps` counts for each round. The check does not run when a turn ends at a limit, with an error or with Ctrl+C.

What it prints:

- `--output-format text`: the answer (this is the default).
- `--output-format json`, or `--json`: one JSON object at the end. The steps go to standard error.
- `--output-format stream-json`: every event as one JSON object per line, and the same final object as the last line. After each reply of the model, a `usage` line gives the sums so far (with the same fields as `usage` below; a reply that was cut off by a stop is not in them). While Eva waits long for the model, a `model_working` line comes after half a minute and then every minute: `seconds` waited, `begun` when the model has already sent something, and a `message` for a person, such as `Still thinking, 3 minutes`.

The final object includes these fields even when a run fails, except where marked optional.

| Field | Meaning |
|---|---|
| `type` | `result` |
| `answer` | The last answer of the model |
| `stop_reason` | How the last turn ended: `completed`, `max_steps`, `no_progress`, `length_limit`, `cancelled`, or `error` when the run failed |
| `steps`, `tool_calls` | Replies of the model, and the tools it started |
| `helpers_started` | Helpers that started during this run, across all check rounds. A queued assignment that never started counts as zero. |
| `verification` | Optional. With `--verify-with`, the lane, test description, result before edits, list of results after edits and latest observation |
| `planning_decision` | Optional. With `--auto-plan`, the primary chose `solo` or `plan`, or Eva used `fallback_solo` after an unclear reply |
| `usage` | `requests`, `tokens_in`, `tokens_cached` (the part of `tokens_in` that the service had kept) and `tokens_out`, added up over the run. A service that does not count tokens leaves `0`. If OpenRouter reports the cost of every reply so far, `reported_cost_usd` gives their sum, including helper replies |
| `refused` | Steps that were not allowed, each one once |
| `session_id` | Pass it to `--session` to go on. `null` when there is no chat, or when it could not be saved, for example because the program that started Eva lets her write nothing in her folder |
| `session` | Short ID for `eva resume` and `--session` |
| `resume` | Command to continue this conversation |
| `model` | The model that answered |
| `checks` | Every run of the check: `passed`, `exit_code` (`null` when the command did not end by itself), `timed_out` and `output`. Only there with `--check`, and `[]` when the check did not run |
| `thinking` | Only when a model on your own server was asked for a level: `level`, `source` (`chosen`, or `server` when Eva picked it) and `instead_of` when the server does not take the level you chose |
| `error` | What went wrong. Only there when the run failed |

The exit code says how it ended:

| Code | Meaning |
|---|---|
| `0` | Finished. With `--check`: the check passed |
| `1` | Failed: no server, no answer, an answer that the safety check of the service stopped, a folder, lane or chat that does not exist, or another error |
| `2` | A wrong option, or no task. A wrong option is explained on standard error, without JSON |
| `3` | The key or the sign-in of the model service is missing, expired or not accepted (HTTP 401) |
| `4` | Stopped at a limit: `--max-steps`, steps without progress, or the length of an answer. The work until then is kept |
| `5` | Finished, but a step was not allowed. `refused` names it; `--yolo`, `--allow` or `--allow-tool` permits it. With `--check` the check decides between `0` and `6`, so look at `refused` there too |
| `6` | Finished, but the check still fails |
| `130` | Stopped with Ctrl+C, or with SIGTERM on Unix |

Key options (`--verify-with`, `--verify-spec`, `--auto-plan`, `--plan-first`, `--sandbox-commands`, `--file`, `--output-format`, `--check` and `--check-rounds` are only for `eva run`; `eva chat` has the others too):

- `--file <PATH>`: send this file along (may be repeated).
- `--check <COMMAND>`, `--check-rounds <N>`: let a command decide when the work is done (see above).
- `--workspace <WORKSPACE>`: folder to work in (defaults to current folder).
- `--provider <local|vertex|chatgpt>`: model provider (overrides `settings.toml`). `chatgpt` is the plan that Codex is signed in to.
- `--account <NAME>`: use the [ChatGPT plan](agent-sign-ins.md#a-chatgpt-plan-in-eva-native) of a sign-in: `chatgpt` for the one Codex itself uses, or the name or ID of an account from `eva chatgpt` (Eva's own sign-in) or `eva accounts list`. A name needs the running Eva. `--model` chooses one of the plan’s models.
- `--project <PROJECT>`, `--location <LOCATION>`: Vertex AI options. The saved session does not keep the project, so give it again with `--continue`, or set it once with `eva settings set vertex.project <PROJECT>`.
- `--thinking <LEVEL>` (also `--effort`): how hard the model thinks: `low`, `medium`, `high`, `xhigh`, `max`, or `default` for the model’s own level. Without it, a model on your own server gets the level of its lane, then `local.thinking_level`, then `high` or the nearest lower level the server takes. Eva says when it used another level than the one you chose. See [Your own model server](models-and-lanes.md#your-own-model-server).
- `--preset <NAME>` starts a new session with a saved [Native preset](#eva-native). Choose either this option or a model, provider or saved session.
- `--no-workers` keeps the job with the main model, even when the message requests a swarm. Both options require a foreground run.
- `--lane <ID>`: use this model of Eva by its ID (from `eva lanes`).
- `--server <SERVER>`, `--model <MODEL>`: explicit model server address and model name.
- `--window <TOKENS>`: how much text the model gets to work with, from `2048` to `1048576`. Without it, Eva [works out the size](models-and-lanes.md#how-much-context-a-model-gets).
- `--yolo` (also `--dangerously-skip-permissions`, `--bypass`): [full access](safety.md#full-access-no-question-at-all), no question at all.
- `--add-dir <FOLDER>`: Eva may also read and change files in this folder (may be repeated).
- `--system-prompt <TEXT>`: your own instructions in place of Eva's. `--append-system-prompt <TEXT>` puts them behind hers.
- `--ask <smart|edits|changes|everything>`: when Eva asks, as in the menu of the web interface (see [Safety](safety.md#work-session-policy-engine)). Without it, `smart` from the Balanced [safety level](safety.md#the-safety-level) on and `everything` at Safe.
- `--allow <files|all>`: skip approval prompts for file edits (`files`, needs the Balanced [safety level](safety.md#the-safety-level); commands still follow `--ask`) or for everything (`all`, needs Turbo).
- Use `-c` or `--continue` for the latest conversation in this folder.
- Use `--session <SESSION>` to open a saved or imported chat by ID, short ID (at least four characters), or words from its name. If several chats match, give more of the ID.
- `-q`, `--quiet`: print only the answer, without progress or the follow-up line.
- `--background` asks the local Eva service to take the task, then prints how to watch or stop it.
  Use a saved project without an OS sandbox and a configured model (`--lane` or `--account`).
  If the service cannot keep your settings, Eva tells you what prevents the transfer.
- `--show-thinking`: show model thinking text when available.
- `--max-steps <N>` (also `--max-turns`): maximum model steps in one turn (default `500`). At the limit the model says what is done and what is left.
- `--command-timeout <SECONDS>`: the longest time the model may ask for when it runs a command (default `600`). A command for which it asks nothing gets 120 seconds. When a command prints more than fits, the model sees the start and the end. The output, without secrets that Eva recognises, stays beside the saved session until you delete it, so that the model can read the rest: up to 1 MB of each output, and the newest 32 of them.
- `--no-web` turns off `read_page` and `search_web` and leaves Firecrawl Local out of the default plugins. Explicit plugin selections still apply.
- `--kit <KIT>`: offer skills from this starter kit by ID (may be repeated).
- `--no-kits`: turn off starter-kit skills for this run.
- `--plugin <ACCOUNT>`: use only this saved plugin account in this run (may be repeated). Use `custom:ID` for a separately registered, enabled [custom server](plugins.md#native-tool-calls). Without it, the run uses the apps that are ready and shared with Eva for all agents.
- `--plugins`: enable all saved plugin accounts for this run.
- `--no-plugins`: use no plugins in this run.
- `--allow-tool <ACCOUNT:TOOL>`: allow a plugin tool to run without asking for this run (may be repeated).

### `eva chat`

Without `--agent` and `--thread`, `eva chat` is the same as [`eva`](#eva-by-itself): Eva works in this folder, and this terminal is all she needs. With one of them it talks to the running Eva: the agents, chats, memory, tools and models are the ones you see in the web interface, and the chat is there too.

```sh
eva chat [OPTIONS]                # the same as eva, with the options of eva run
eva chat --continue               # the same as eva -c
eva chat --agent NAME             # talk to an agent of the running Eva; eva is the main one
eva chat --agent NAME --continue  # go on with the last chat there
eva chat --thread ID              # open one chat (see eva sessions)
```

A new chat with an agent belongs to the project that contains your current folder. If that folder is in no project, the chat has no project.

Type `/` for the list of commands, or `?` on the empty line for the keys. Both are in [Commands and keys of a conversation](#commands-and-keys-of-a-conversation).

- **Writing.** Enter sends. Alt+Enter, Ctrl+J or a `\` before Enter starts a new line. Up and Down move through the draft, including wrapped rows. On an empty line they recall earlier messages from this folder.
- **Long drafts.** Alt+E opens a folded paste for editing. Page Up and Page Down move through the draft. The numbers below show how many rows are above and below the visible range. Ctrl+Home and Ctrl+End jump to the beginning and end. Hold Shift while moving to select text. Type or paste to replace it, or press Esc to clear the selection. The mouse wheel and mouse selection stay with your terminal.
- **Files.** Ctrl+V pastes a copied picture or file (Alt+V when the terminal keeps Ctrl+V for itself), and a file dropped on the window goes along too. They wait above the line, for example as `[Picture 1 door.png]`; Backspace in an empty line takes the last one away. Chat takes the same files as the [web page](web.md), and says the same when one cannot go along; the others still go. A picture larger than 10 MB, or of a kind such as HEIC, goes as a smaller copy that `sips` (part of macOS), `magick` or `ffmpeg` makes. A copied table is pasted as text. In a folder conversation, Word, Excel and PowerPoint files go along as text as well. On Linux, pasting with Ctrl+V needs `wl-paste` (Wayland) or `xclip` (X11).
- **Pictures in replies.** In iTerm2, WezTerm, Kitty or Ghostty, start with `EVA_INLINE_IMAGES=1 eva`. In a local folder, `/show demo-scene/preview.png` previews a still PNG without asking a model or opening a viewer. Eva can also show project PNGs in replies and draw a chart under a time series. Only use this in folders you trust. A reply can name a file to display. Remote links stay links. Eva reads up to 8 MiB and 4 million pixels per PNG. She keeps text output over SSH, in a terminal multiplexer and in plain mode. If Command+V opens the terminal's paste menu, use Ctrl+V to paste directly into Eva.
- **`@`** finds a file or folder of the project while you type, without the ones that git ignores. In a chat with the running Eva it finds chats, Work sessions, projects, agents and your other computers too. [The name of a computer](other-computers.md#name-a-computer-in-a-message) counts without the sign as well; when it is a plain word, Tab behind it does that.
- **Copying.** `/copy` uses the clipboard of this computer. Over SSH it asks your terminal to copy, which some terminals allow only after a change in their settings. Selecting text with the mouse works as always.
- **While Eva answers.** You can write the next message. Ctrl+C or Esc stops the answer. Ctrl+C twice, or Ctrl+D, leaves.
- **When Eva asks,** the step stands on a card with the choices, see [below](#steps-changes-and-questions). While asking is off, the last line says **Allow everything** until you type `/ask` (see [Safety](safety.md#allowing-everything-for-one-session)). Text that you were typing when the question appeared is kept for the next message.
- **After each answer** that took a while, one line says how it ended: `▪ Done · 1 min 32 s · 9 steps · 3 files +41 −7 · tests passed · 14:31` (steps include helpers). When files changed, it says **tests passed** only if Eva saw a test command end well after the last change, and else **not checked** and why. A stop says **Stopped**, a failure **Failed**, and a plan that was not finished stays above it as text.

A conversation in a folder takes the options of `eva run`, such as `--server`, `--session` or `--allow`. `--local` is from earlier and changes nothing any more. `eva chat` with input from a pipe prints plain text; add `--agent` or `--thread` to ask the running Eva.

- **The last line** says what Eva does without a question, the model and its effort, how full the conversation is, what it cost so far, the tokens the model read and wrote, the folder with its branch, and the chat name right-aligned at the edge. While Eva works it also says how many tokens come in a second and, for a model server of yours, how many of its places Eva uses. Only what is known is there. When room is short, token totals, effort, branch and context drop before the chat name is shortened; the mode stays whole.
- **How full** (`38% used`) counts up to the point where Eva makes the conversation shorter by herself. A `~` before the number means that Eva counted, because the model did not say.
- **What it cost** is `free` on your own server, `worth $X.XX, in plan` with a subscription (computed from public list prices with reused tokens priced at the cache rate when known), or an amount paid with an API key. Plan worth and paid money are never added together; an unknown model stays `price not known`, never `0`. At 80 % and 95 % of a plan window, Eva prints one quiet line after the answer.
- **While Eva works** one line says what she does and for how long, and with a llama.cpp server how much of the text the model has read. The plan and the helpers stand above that line. When the dot is empty (`○`), nothing was heard from the model for ten seconds.
- **Helpers and per-message words.** In an interactive folder chat Eva can use helpers under your approval rules. With a Native preset, both folder chat and `eva run` can offer up to four read-only helpers per message to read and search project files. Use `--no-workers` to work alone, even for a swarm request. Writing `swarm`, `orchestrate`, `subagents`, `several agents`, `more agents`, `multiple agents` or `parallel agents` asks for a team explicitly. These helpers can also use available web tools and run commands under the same approval rules as the parent. A swarm can use up to four helpers at once and twelve per message. Helpers cannot delegate. Writing `ultrathink` asks for the deepest thinking level the main model supports for that message alone.
- **Ctrl+L** draws the rows at the bottom again after another program wrote over them. When you pull the edge of the window, Eva waits until it stands still (in tmux up to ten seconds, elsewhere one); what comes meanwhile is shown then.
- **Ctrl+Z** gives the terminal back to the shell, and `fg` brings Eva back. When Eva is ended from outside, with `kill` or a closed window, the terminal works as before. Only `kill -9` leaves her no time: type `reset` and Enter then, even if you do not see what you type. The next start of Eva repairs it too.

#### Steps, changes and questions

This is the same in `eva chat`, with `--local`, in `eva work attach` and in `eva run`.

```text
✓ Read src/sum.rs and src/cart.rs · 1 s
✓ Changed src/sum.rs +1 −1
    5     for item in items {
    6 −       sum += item.price;
    6 +       sum += item.price * item.count;
    7     }
× Ran cargo test · 12 s · exit 101 · Ctrl+O shows it
– Not done: git push origin main · you said no
```

- **Steps.** Steps that only look are one row together. Every other step is a row of its own when it ends, and a step that failed or was not done says why.
- **Changes.** Up to twelve lines of a change stand below its row. A line that is too wide ends with `…`.
- **Ctrl+O** (not in `eva run`) opens a window with every step of the conversation since you opened it: all lines of a change, all of a command and what it printed. Left and Right go to another step, Up and Down move, Esc closes it. A command that was started by another program than Eva Native shows only its row. When Eva needs an answer, the window closes by itself.
- **Helpers.** While helpers run, each has a row above the input with its status, steps, fullness and time, and finished ones stay as a short row until the answer ends. **Left** on an empty line, or `/helpers`, opens the list of all helpers of this conversation (while Eva works and afterwards): Enter opens one to follow its steps and Markdown report (Enter or Ctrl+O on a step shows it whole), Left and Right move to the neighbour, `x` stops one without asking, and Esc goes back. When Eva needs an answer, the window closes by itself.
- **The plan** stands above the work line. Ctrl+T shows it whole, as one row, or not at all. What is left of it is printed once at the end.
- **A step that needs your yes** stands on a card with every line of a change. A command of more than eight rows is folded at first: **Ctrl+O** opens it, and so does a yes, so that you allow nothing that you have not seen. When more than 2,000 lines of a file come or go, every new line stands there, and in a folder also how many lines go. Choose with arrow keys and Enter, or with the number: `1` allows once, `2` allows this kind in this session, `3` denies, and `4` denies and lets you write what Eva should do instead. The letters `y`, `n` and `a` go to the first three choices, and Enter confirms, so a word that you were writing answers nothing. A number always means the same: when Eva does not offer `2`, that number is missing. `e` goes to the choice that allows everything for this session. That needs a second yes. Enter does nothing until you have moved to a row, and keys that you pressed before the question was there, or a pasted text, never answer it. Text that you were typing or pasted is kept for the next message.
- **How long it waits.** In a chat with the running Eva the last row says until when. When nobody answers, Eva does not do the step. In Work a question stays open until you answer.
- **A question of the agent** is a list with numbers. The one it would take comes first. With **Something else** you answer in your own words, and with Esc it goes on without an answer.
- **When something goes wrong,** up to three rows say what happened and what helps. A message that could not be sent is back in the line.
- **What comes next.** When the agent proposes a next step, it stands dim in the empty line. Tab takes it, Tab again takes the next one, and only Enter sends it.

Colours, motion and signs are settings, see [How Eva looks in the terminal](#how-eva-looks-in-the-terminal). With `TERM=dumb`, nothing is drawn twice: each state is a printed row, and a question takes a number and Enter.

### Commands and keys of a conversation

In the table, **folder** is a conversation in a folder (`eva`, `eva chat`), **chat** is one with an agent of the running Eva (`eva chat --agent`, or a chat opened in `eva home`), **Work** is `eva work attach`, and **home** is `eva home`. The list behind `/` shows only what works in the place where you are. It also finds a command by another word: `/clear` finds `/new`, and `/short` finds `/compact`.

<!-- commands -->

**Conversation**

| Command | Does | Where |
|---|---|---|
| `/new` | A new conversation. The old one stays | everywhere |
| `/resume` | Go on with an earlier conversation | everywhere |
| `/scrollback` | Print this chat’s messages in the terminal | folder |
| `/rename` | Give this conversation another name | folder, chat, Work |
| `/fork` | Go on in a copy. This one stays as it is | folder, chat, Work with OMP |
| `/rewind` | Go back to an earlier message of yours | folder, chat |
| `/undo` | Put back the files Eva changed last | folder, chat, Work with Eva Native |
| `/redo` | Take the last /undo back | folder, chat, Work with Eva Native |
| `/retry` | Ask your last message once more | folder, chat |
| `/compact` | Make the conversation shorter now | folder, chat, Work with Eva Native or OMP |
| `/context` | What fills the conversation | folder, chat, Work |
| `/btw` | A question beside the work. It is not kept | folder, chat, Work with Eva Native |
| `/export` | Write the conversation into a file here | folder, chat, Work |
| `/copy` | Copy the last answer. Also /copy code and /copy diff | folder, chat, Work |
| `/find` | Find words in earlier chats | home, folder, chat |
| `/delete` | Put this chat away | chat |

**While Eva works**

| Command | Does | Where |
|---|---|---|
| `/stop` | Stop what Eva does now | folder, chat, Work |
| `/steer` | Guide the next step with a message | folder, chat, Work |
| `/queue` | The messages that wait | folder, chat, Work |
| `/background` | Leave. The work goes on | folder, chat, Work |
| `/tasks` | Everything that is at work now | home, chat, Work |
| `/helpers` | The helpers of this conversation | folder, chat, Work |

**Model and numbers**

| Command | Does | Where |
|---|---|---|
| `/model` | Choose the model | everywhere with Eva Native or OMP |
| `/login` | Sign in to a plan or a service, or see what is ready | everywhere |
| `/logout` | Sign out, or take a key away | everywhere |
| `/effort` | Choose how long the model thinks | folder, chat, Work with Eva Native or OMP |
| `/usage` | Plans, tokens and worth, here and in the last days | everywhere |
| `/status` | What this conversation uses | folder, chat, Work |

**Safety**

| Command | Does | Where |
|---|---|---|
| `/mode` | What Eva asks before she does it | folder, chat, Work |
| `/level` | How much Eva may do on this computer | everywhere |
| `/yolo` | Full access: Eva asks nothing | folder |
| `/plan` | Eva only writes a plan. You say when she does it | folder |
| `/add-dir` | Open another folder for this conversation | folder |
| `/cd` | Go to another folder. A new chat begins there | folder |
| `/ask` | End full access and what you allowed | folder, chat, Work |
| `/allowed` | What ran without a question | folder, chat, Work |

**Files**

| Command | Does | Where |
|---|---|---|
| `/diff` | What changed in the project | folder, chat, Work |
| `/review` | A careful look at the changes | folder, Work with Eva Native |
| `/init` | Write or improve the project guide | folder, Work with Eva Native |
| `/file` | Send a file along: /file and its path | folder, chat, Work |
| `/show` | Show a project PNG in this terminal | folder |

**What Eva knows and has**

| Command | Does | Where |
|---|---|---|
| `/skills` | The skills. Enter puts one into the line | folder, chat, Work with Eva Native or OMP |
| `/plugins` | The apps this conversation may use | folder, chat, Work with Eva Native |
| `/reload` | Read the folder's rules and skills again | folder |
| `/hooks` | Programs of yours that Eva runs while she works | everywhere |
| `/agents` | Talk to another agent | home, chat |
| `/memory` | What Eva remembers. A sentence behind it is added | everywhere |
| `/goal` | Work on until a goal is reached | folder, Work |

**Look and help**

| Command | Does | Where |
|---|---|---|
| `/help` | The commands | everywhere |
| `/theme` | Choose the colours | everywhere |
| `/settings` | Everything you can change, with its value now | everywhere |
| `/keys` | All keys | everywhere |
| `/doctor` | What is wrong, and what helps | everywhere |
| `/home` | Everything of Eva: chats, work, projects | folder |
| `/about` | Eva's version, the model and the folder | folder |
| `/web` | Open this place in the browser | home, chat, Work |
| `/quit` | Leave | everywhere |

<!-- commands -->

- **Going back.** `/undo` takes back what Eva changed in files with her last message that changed any. It shows the files first and asks. A file that somebody else changed since then stays as it is, or only its untouched newest part goes back; the list says which. Files that changed while a command ran are listed separately, because Eva cannot tell whether you wrote them. **All, I wrote none of them** takes them back too, and **Only what Eva wrote** leaves them. Files of the project that a command deleted, moved or wrote over come back too: up to 5 MB a file and, for what Git does not hold, up to 1,000 files and 50 MB for one command. A new file that a command made goes away again when nobody changed it since; a very large one, and one in a folder that Git leaves out, stays. When a command changed something Eva could not keep, the list says so. It leaves out build folders such as `dist` and `node_modules`. What else a command did is not undone, and the list names those commands. `/redo` turns the last `/undo` around. Eva hears about both with your next message. After `eva run --check` with several rounds, one `/undo` takes all rounds back and says how many there were. The page has the same as [buttons under the answer](web.md#see-and-undo-a-change).
- **`/rewind` and `/fork`** change the conversation and no files. The copy has a name of its own in the lists: "Copy of …", or "…, from message 3".
- **`/delete`** puts the chat away at once; `/delete undo` brings it back within 60 seconds.
- **`/compact WORDS`** passes your words to the summary (for example `/compact keep the names`). When Eva shortens a long chat, she keeps short excerpts of recent instructions alongside the summary if space allows. These can help after a restart. An earlier tool call with no recorded result gets a reminder to check before repeating it.
- **`/find WORDS`** searches earlier chats of this folder, or all chats and Work sessions when Eva runs in the background.
- **`/btw`** asks the model something beside the work, also while Eva works. The question and its answer are not kept, and the model cannot use tools for it.
- **`/mode` or `/level`.** `/mode` says what Eva asks you about in this conversation: `/mode ask` (older name: `/mode everything`), `/mode changes`, `/mode edits`, `/mode smart`, `/mode allow` or `/mode full`. Shift+Tab goes through the first four. `/mode full` is [full access](safety.md#full-access-no-question-at-all), where nothing asks. **Allow everything** (`/mode allow`, the list of `/mode`, or a question of Eva) is only where the level allows it, and needs a second yes. At the level Safe, choosing `changes`, `edits` or `smart` with `/mode` at a terminal on this computer offers to raise the level to Balanced and switch in one go; Shift+Tab stays at `ask` and points to `/mode`. `/level` is the [safety level](#eva-level) of the whole computer. Only a person at a terminal of their own can raise the level, choose a mode that asks less, or start a line with `!`. A terminal that Eva or one of her agents started is told no.
- **`/plan TASK`** lets Eva look and write a plan. Until you say yes she changes nothing, whatever else is allowed; tests and read-only commands may run. After the plan you choose: do it, change the plan, or only talk on.
- **`/goal TEXT`** in a folder starts a task. After the first answer Eva can take up to 50 more turns on her own. She pauses when she needs you, when you press Esc or when you send a correction. Type `/goal go on` to continue or `/goal off` to clear the goal.
  Reopening the same chat in the same folder brings back a saved goal paused. A new chat or a copy starts without it. Your permission settings still apply. Finish planning before you start or resume a goal.
  If Eva says she is done while a recorded test failure from this goal still needs a matching check, she asks the model to fix it and rerun the test. If the model claims success again with that failure still open, Eva pauses.
- **`/yolo`** is `/mode full` in a folder chat. You can type it while a tool waits for approval.
  At a tool question in a folder chat, an Eva Native project chat or a Native Work session,
  type `/mode`, `/mode smart` or `/ask` and press Enter. Eva checks the pending step again
  under the new mode. To allow only web research, choose **Always this chat** on
  a search or public page. This allows searches and public page reads until `/ask`,
  a change of mode, or the end of the chat. Search terms and addresses leave your computer.
- **`/add-dir PATH`** opens another folder for this conversation, by the same rules. Without a path it lists the open ones.
- **`/cd PATH`** begins a new conversation in another folder. The one before stays; full access that you typed goes along, and full access that you chose for one folder stays there.
- **`/plugins`** shows what Eva can use here, as [`eva batteries`](#eva-batteries) does, and offers to get what is missing.
- **Skills of your project.** In a folder and with `eva run`, Eva reads `.eva/skills/<name>/SKILL.md`, and the same below `.agents/skills` and `.claude/skills`, from the folder up to the top of the Git repository. A skill gives no rights: Eva asks as before.
- **What Eva remembers.** `/memory` and the memory of the model work in the chat of a folder and in `eva run` while Eva runs in the background (`eva service start`).
- **`/login [NAME]` and `/logout [NAME]`** work everywhere in the terminal (`home`, `folder`, `chat` and `Work`). They open the same list as [`eva login` and `eva logout`](#eva-login-and-eva-logout), accept the same names and trailing `code`, and hide any key pasted into the list or typed behind the command. Only a person at a terminal can use them.
- **`/usage` and `eva usage [--days N] [--json]`** show **Your plans** first (bars and reset times for Codex, Claude Code, Antigravity, and API-key balances from OpenRouter, DeepSeek and others, asked side by side at most once a minute; `/usage` shows cached numbers at once and updates rows in place as answers arrive), then this conversation, then the last 7, 30 or 90 days by model and account with free, plan worth and paid money kept apart. Signed-in programs that do not report remaining quota say so in one dim line.
- **`/settings`**, or `/config`, is one list of what you can change, with the value now and where it holds: this chat, new ones too, or this whole computer. Enter opens the choice that also has a command of its own, such as `/model`, `/effort`, `/mode`, `/level` and `/plugins`. After a choice the list comes back at the same row, and Esc leaves it; while Eva works it closes after one choice. Web search, accounts and keys, how Eva looks and all other names of [`eva settings`](#eva-settings) are there too, each with what it does. In Chat and on the overview **Model of new chats** sets the model that every new chat begins with. `/settings web`, `accounts`, `look` and `all` go straight to a part, and in Chat and on the overview `new-chats` too. **Accounts and keys** opens the list of [`/login`](#eva-login-and-eva-logout). Only a person at a terminal of their own can change something there.
- **A command of another place.** When a command does not work where you are, Eva says where it does and does nothing else.
- **`/export`** writes a new Markdown file into the project folder and never replaces one. A name can stand behind it.
- **`/doctor`** shows only what is not right, what this terminal can do, and what Eva cannot use yet.
- **Waiting.** While Eva looks something up you can go on typing, and Esc stops the waiting. With Gemini on Google Vertex AI, the work line says whether Eva waits for Google's sign-in or for Google, and Eva starts fetching the `gcloud` token while you type so the first message does not wait for `gcloud` to start.

#### Keys

Press `?` on an empty line for a short card of keys, or `/keys` for all of them.

While Eva works, Enter queues your draft. Press ↑ on an empty line to edit the
last queued message. When you see **Enter send after step**, press Enter on
the empty line to send the first queued message once Eva finishes the current
step. You can also type `/steer` or `/steer your message`. Eva keeps the
results so far. If the answer has already ended, a file needs to go along or
the agent cannot take a message mid-turn, the message goes first next turn.
Esc still stops the work and puts unsent messages back in the input line.

In the browser, **Send now** beside a queued message shows when you can use
Enter on an empty draft. In Eva Native, the current step finishes first.
The message waits for the next turn if the agent cannot take it yet. If the
browser loses contact before confirming delivery, check the conversation
before trying again. Scroll up to read older replies and use **Latest** to
return to the answer.

<!-- keys -->
| Key | Does |
|---|---|
| Enter | sends. While Eva works the message waits |
| Alt+Enter, Ctrl+J, \ Enter | a new line |
| Up, Down | move by screen row. On an empty line, recall messages |
| Page Up, Page Down | move a page within the draft |
| Ctrl+Home, Ctrl+End | go to the start or end of the draft |
| Shift with arrows, Home or End | select text. Type to replace it or press Ctrl+W to cut it |
| Tab | takes the suggestion, or completes / and @ |
| /  @  ! | a command, a file, a line for the shell |
| Ctrl+V | pastes a picture, a file or text |
| Alt+E, Alt+A | at pasted text: edit or fold it, or attach it as a file |
| Esc Esc | goes back to an earlier message |
| Esc Esc, with text | clears the line. Up brings it back |
| Ctrl+R | finds an earlier message |
| Ctrl+G | writes the message in your own editor |
| Ctrl+S | puts the draft aside, and brings it back |
| Ctrl+W, Ctrl+U, Ctrl+K | cut a word, to the start, to the end |
| Ctrl+Y, Ctrl+_ | bring back what was cut, undo in the line |
| Alt+Left, Alt+Right | one word back, one word on |
| Esc | stops Eva. Your draft stays |
| Enter, empty line | sends the first waiting message at the next opportunity |
| Shift+Tab | changes what Eva asks before she does it |
| Ctrl+X | the list of models |
| Ctrl+B | leaves. The work goes on |
| Ctrl+C | stops Eva, or clears the line. Twice leaves |
| Ctrl+D | leaves |
| Ctrl+Z | Eva sleeps. fg brings her back |
| Left, empty line | the helpers of this conversation |
| Ctrl+O | every step of this conversation, whole |
| Ctrl+T | the plan: as a list, as one row, or not at all |
| Ctrl+L | draws the screen again |
| ? | this card, on the empty line |
<!-- keys -->

In tmux, press Ctrl+B twice. In Work, Ctrl+C leaves and the work goes on. Ctrl+G uses the editor in `VISUAL` or `EDITOR`. A pasted text of more than ten lines or 1,500 signs stands in the line as a few words (numbered when there are several) and is sent whole; at it, Alt+E edits or folds it again, Alt+A attaches it as a file, Backspace removes it, and a paste larger than a quarter of the model's window becomes an attached file by itself. Ctrl+O also shows sent pasted text whole. Words that change a turn (such as `ultrathink`, `swarm`, `orchestrate` and "several agents") are coloured in the line and after sending, with a dim hint below the line.

#### A line for the shell

A line that starts with `!` runs in your own shell (PowerShell on Windows), in the folder of the conversation: `!git status`. It cannot ask you anything back. You see the output at once, and Eva gets the command and its output with your next message. With `!!` Eva does not get it. Esc stops the command and everything it started. Keys and passwords that Eva recognises are left out of what she gets. The line runs with your rights and without a question, because you typed it. In a session on another computer `!` is not there.

For a line proposed by the model, Eva Native uses Bash on macOS and Linux when it is on the path. Otherwise she uses `sh`. Windows keeps `sh` when available. A simple program with arguments can run directly. The same permission rules apply to both shells.

#### Commands of your own

A Markdown file is a command: `release.md` becomes `/release`, and its text is sent as your message. Eva looks in these folders:

- `<EVA_HOME>/commands/` for you, in every project
- `.eva/commands/` and `.claude/commands/` in the project

```markdown
---
description: Write the notes of a release
---
Write the notes for version $1. Keep them short. $ARGUMENTS
```

`$ARGUMENTS` becomes everything you type behind the name, and `$1` to `$9` single words of it. Without either, your words are added at the end. Nothing in the file is run. A file can have up to 32 KB, and it cannot take the name of one of Eva's commands. Because somebody else may have written a file of the project, Eva shows its text and asks before she sends it the first time, and again after it changed.

#### Programs of your own

Eva can run a program of yours at four points of her work in a folder:

| Setting | When it runs |
|---|---|
| `programs.before_step` | Before each step. Exit code 2 stops the step, and Eva reads what the program wrote to standard error |
| `programs.after_step` | After each step, for example to format a changed file |
| `programs.when_done` | When an answer is complete |
| `programs.status_line` | Its first line stands below the input, in place of the model, the cost and the folder. What Eva does without a question always stays there |

```sh
eva settings set programs.when_done "say done"
eva settings unset programs.when_done
```

The line runs in your shell, in the folder of the conversation, with your rights and without a question. On its input it gets one JSON object: `event` and `folder`, and for a step `tool` with `arguments` before it, or `ok`, `summary` and the changed `file` after it. A program has 60 seconds, the status line 5. When `programs.before_step` cannot run or takes too long, the step does not run.

They stand in `<EVA_HOME>/settings.toml` and never in a project, because somebody else may have written a project. Only a person at a terminal of their own can set one. They count for `eva` in a folder and `eva run`, from the next start. `/hooks` shows the four.

### `eva routines`

List, add, inspect, edit, run, stop, enable, disable, or remove scheduled routines on `eva-d`. See [Routines](routines.md) for schedule forms, unattended safety rules, and `[routines]` settings.

```sh
eva routines
eva routines list
eva routines add <SENTENCE> [--yes] [--name <NAME>] [--agent <AGENT>] [--model <MODEL>] [--daily <TIME> | --weekdays <TIME> | --weekly <DAYS TIME> | --monthly <DAYS TIME> | --once <DATE TIME> | --every-hours <N> | --manual | --after-run <WHEN>] [--plugin <ACCOUNT>] [--site <HOST>]
eva routines show <ID_OR_NAME>
eva routines edit <ID_OR_NAME> [--name <NAME>] [--prompt <TEXT>] [--agent <AGENT>] [--model <MODEL>] [--daily <TIME> | --weekdays <TIME> | --weekly <DAYS TIME> | --monthly <DAYS TIME> | --once <DATE TIME> | --every-hours <N> | --manual | --after-run <WHEN>] [--plugin <ACCOUNT> | --no-plugins] [--site <HOST> | --no-sites]
eva routines run <ID_OR_NAME> [--no-wait | --wait-secs <N>]
eva routines stop <ID_OR_NAME>
eva routines runs <ID_OR_NAME> [--limit <N>]
eva routines enable <ID_OR_NAME>
eva routines disable <ID_OR_NAME>
eva routines remove <ID_OR_NAME> [--yes]
```

- `list` (default): print a table with `Name`, `When`, `Next`, and `Last` columns (`off` when disabled, `-` when manual or after-run, `never` when never run).
- `add`: draft a routine from a plain-English sentence, confirm (unless `--yes`), and save it. `--daily` and `--weekdays` accept 24-hour or 12-hour times (such as `08:00`, `8:00`, `8`, `7.30`, `6:15 pm`, `6:15pm`, `12 am`, `12 pm`, or `7.30 a.m.`) and several of them, such as `"09:00,17:00"`. `--weekly` takes days first, such as `"mon,thu 09:00"` or `"mon every 2 weeks 09:00"`, and `--monthly` too, such as `"first mon 09:00"`, `"1,15 09:00"` or `"last day 18:00"`. `--after-run` accepts `any`, `failed`, or `done`. `--model` names the one model of Eva Native that answers, by its ID or name in `eva models menu`, or as `lane:<ID>:<LEVEL>` with a thinking level. When it is not available, the run fails and says so. When the sentence has a rule that no schedule keeps, such as "every 90 minutes", and no option names another schedule, the command says so, creates nothing and exits with `2`.
- `show`: print a routine's full configuration, prompt, last run summary, any after-run trigger line, and any refused steps.
- `edit`: change one or more fields on an existing routine and print the updated details (at least one change option is required; `--plugin` replaces existing plugins and conflicts with `--no-plugins`; `--site` replaces the websites it may read and conflicts with `--no-sites`; `--model default` goes back to the usual models of the agent).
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
  Schedule: Weekdays at 07:30
  Next:     Mon, Dec 7 at 07:30 · Tue, Dec 8 at 07:30 · Wed, Dec 9 at 07:30
  Agent:    eva
  Prompt:   Summarize tasks in demo-repo
Created routine 'Summarize tasks in demo-repo' (11111111-2222-3333-4444-555555555555) — Weekdays at 07:30.
```

Example (`eva routines list`):

```text
Name                          When                    Next                 Last
Summarize tasks in demo-repo  Weekdays at 07:30       Mon, Dec 7 at 07:30  done
Explain failed runs           After a Work run fails  -                    done
```

For runs triggered by a finished Workbench run, `show` and `runs` print `Started after run <run_id> failed` or `Started after run <run_id> succeeded`. When a run had steps that were refused because nobody was there to approve them, `show`, `run`, and `runs` print them under `Not done because nobody was there to approve:`.

For a routine that also answers in [your Telegram chat](routines.md#in-your-telegram-chat-as-well), `show` prints `When done: Sends its answer to your phone chat`, and `show` and `runs` print what happened to each answer, such as `Sent to your phone chat` or `Not sent: quiet hours`. You turn this on in the web interface on the computer that runs Eva, not with a command.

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

### `eva login` and `eva logout`

`/login` in a chat and `eva login` in a shell open the same list. What is ready stands on top, and typing finds the rest. See [Sign in](agent-sign-ins.md) for every ID and provider rule.

```sh
eva login                       # choose from the list (or print the list without a terminal)
eva login <NAME>                # go straight to that plan, program or service
eva login <NAME> code           # ask for a code or no-browser login on another device
eva login --list                # print ready and common rows without signing in
eva login --list --json         # JSON for all rows (eva login --json does the same)
eva logout [<NAME>]             # choose from what is signed in, or go straight to NAME
```

- **Arguments and flags of `eva login`:** `NAME` is an ID from the [sign-in table](agent-sign-ins.md#ways-to-sign-in) (such as `chatgpt`, `claude`, `openrouter`, `openai`, `address`, `key`, `local`) or unique words that match one row. `eva login codex` goes straight to ChatGPT through Codex. Putting `code` behind `NAME` asks for a device code or no-browser sign-in. `--list` conflicts with `NAME` and prints ready and common rows only. `--json` prints one JSON object (`sign_ins`, each row with `id`, `name`, `ready`, `state`, `proof` and `read_on`) for all rows. Without a terminal, `eva login` with no `NAME` prints the list; `eva login <NAME>` exits with code `2`.
- **Arguments and flags of `eva logout`:** optional `NAME` (such as `chatgpt`, `claude`, `openai` or `address`). Without `NAME`, Eva shows only what is signed in or has a key. `eva logout` needs a person at a terminal and refuses `--json` (exits with code `2`).
- **`/login` and `/logout`:** work everywhere in the terminal (`home`, `folder`, `chat`, `Work`) with the same `NAME` and trailing `code`.

| Kind | Examples of `NAME` | What happens |
| --- | --- | --- |
| ChatGPT plan | `chatgpt` | Offers **Eva's own sign-in** in your browser or **Through Codex** (over SSH, Codex comes first because it has a device code). Eva Native answers with the plan afterwards. Both ways support multiple accounts. |
| Vendor coding programs | `claude`, `antigravity`, `copilot`, `grok`, `cursor`, `kimi`, `qwen`, `opencode`, `goose`, `gemini-cli` | When missing, Eva offers the vendor's own install command after one yes. Then the program opens its own login in your terminal (or tells you what to type inside it). Eva never reads its sign-in. It answers in a chat with the running Eva: `/model <id>`. |
| OpenRouter | `openrouter` | OpenRouter's page makes a key for Eva after you agree, or you paste one. |
| Google Cloud and Vertex AI | `google-cloud`, `vertex` | `gcloud` signs you in and asks for your project, or you paste one Vertex AI API key for Gemini. |
| API keys and plans with a key | `gemini`, `openai`, `anthropic`, `xai`, `deepseek`, `mistral`, `groq`, `together`, `huggingface`, `opencode-zen`, `opencode-go`, `kimi-plan`, `kimi-plan-china`, `minimax`, `qwen-coding`, `qwen-tokens`, and more | Paste a key in a hidden field. Plans with a condition show their rule first (no routines for Kimi plans, MiniMax M Plan and Qwen plans; Alibaba Cloud does not name Eva). |
| Any key or any address | `key`, `address` | `key` finds the service from how the key begins, or asks you without trying it anywhere. `address` takes any OpenAI-compatible URL, checks it without a key first, and then takes a key if needed. |
| This computer | `local` | Scans this computer for Ollama, LM Studio, llama.cpp, vLLM and other local servers. |
| Blocked plan | `zai-plan` | Explains that Z.AI allows its plan only in named programs (such as OpenCode, Goose and Claude Code) and that a pay-by-use key (`zai`) works in Eva Native. Z.AI coding-plan URLs are blocked under `address` too. |

- **A key is hidden while you type or paste it.** Eva asks only its own service once for its models, and keeps the key in your OS credential vault. When no vault opens (as often over SSH), Eva says so before you paste and offers an owner-only file (`<EVA_HOME>/plugin-secrets.json`). A key typed behind `/login` or `/logout` is refused and replaced by dots on screen and in history. Behind `eva login` it is refused too, but your shell may keep command history: make a new key.
- **One key reaches every model of its service.** In a shell, Eva offers to choose a model for the current folder right afterwards. When Eva runs in the background, a new key goes to her so Chat, Work and the web page have it too; without her it goes into `eva.toml` as with [`eva lanes add`](#eva-lanes).
- **Over SSH** no browser opens. You get an address and a code (or for Eva's own ChatGPT sign-in, an `ssh -L` command).
- **Signing out:** `/logout` and `eva logout` ask first before signing out of a vendor program, because that signs the program out everywhere on this computer. For Eva's own ChatGPT sign-in, sign-out ends it here and at OpenAI. For API keys, Eva removes the key and its models here while leaving the key active at the provider.
- **Only a person at a terminal** can sign in or out. An agent of Eva, or a terminal that Eva started, is told no.

`eva accounts`, `eva lanes add` and **Models → Add an account** work as before.

### `eva chatgpt`

```
eva chatgpt [list]
eva chatgpt sign-in [--account <NAME>] [--turn-on] [--no-browser]
eva chatgpt models [<NAME>]
eva chatgpt sign-out <NAME> [--remove]
```

[Eva's own sign-in to ChatGPT](agent-sign-ins.md#sign-in-with-chatgpt-in-eva-herself), which needs neither Codex nor a running Eva. `NAME` is the e-mail address or the ID (`cg_…`) that `eva chatgpt` shows.

- `sign-in` opens OpenAI's page in your browser and waits up to 10 minutes. `--no-browser` only shows the address, and over SSH that happens by itself. `--account` signs in again to an account. `--turn-on` asks again for the use of the plan.
- `sign-out` ends the sign-in here and at OpenAI. `--remove` forgets the account too.
- Only a person can sign in or out. An agent that Eva started cannot.

Use an account with `eva run --account <NAME>`, `eva chat --local --account <NAME>` or `eva work start PROJECT --harness eva --connection <ID>`.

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

### `eva work` and `eva preset`

Start and control persistent daemon-owned interactive Work Sessions from your terminal (the CLI twin of **Work** in the web interface, replacing manual tmux tabs):

```sh
eva preset list                                     # list OMP presets, FreeHand connections, and OS sandbox status
eva preset add daily openrouter/vendor/model --thinking high
eva preset add coding vendor/main --thinking medium --role plan=vendor/large:high --role task=vendor/fast
eva work start demo-repo --harness omp --connection default --preset coding --attach
eva preset export setup.json                         # create a new file
eva preset import setup.json                         # preview without writing
eva preset import setup.json --apply                 # add reviewed choices
eva work                                            # show the Work hub (Needs you, projects, active sessions)
eva work connections [--json]                       # list saved accounts and host support
eva work start [PROJECT] [--harness omp|freehand|claude|codex|eva] \
  [--connection <ID|default>] [--preset <NAME|provider/model>] [--trust read-only|strict|ask|edits|smart|experienced_engineer|turbo] \
  [--once|--remember] [--project-tools] [--messages-only] [--saved-tools [--only-saved-tools]] [--advisor] [--worktree] [--attach|--wait] [PROMPT...]
eva work start demo-repo --harness eva --connection chatgpt [--model <MODEL>] [--effort <LEVEL>]  # a ChatGPT plan
eva work ls
eva work show <SESSION_ID>
eva work model <SESSION_ID> [--find <TEXT>]      # search the running OMP session's models
eva work model <SESSION_ID> <PROVIDER/MODEL>     # change its main model without sending a message
eva work attach <SESSION_ID>                     # follow the session, write to it and answer it
eva work send <SESSION_ID> [--wait] <TEXT>
eva work queue <SESSION_ID> <TEXT>
eva work steer <SESSION_ID> <TEXT>
eva work stop <SESSION_ID>                       # interrupt current turn; waiting messages are held
eva work waiting <SESSION_ID>                    # list the messages that wait
eva work waiting <SESSION_ID> --send <NUMBER>    # send one now; --remove <NUMBER> drops it
eva work resume <SESSION_ID>                     # resume the same conversation and account
eva work resume <SESSION_ID> --model <PROVIDER/MODEL>  # continue an OMP session with another model
eva work answer <SESSION_ID> <REQUEST_ID> <ANSWER>
eva work allow <SESSION_ID> <REQUEST_ID> [--session]
eva work deny <SESSION_ID> <REQUEST_ID>
eva work end <SESSION_ID>
eva work rename <SESSION_ID> <NEW_NAME>
eva work archive <SESSION_ID> [--undo]           # off the list, nothing deleted; see: eva work ls --archived
eva work delete <SESSION_ID> --yes               # delete Eva's saved history of a closed session
eva work copies [--pulls]                        # list work copies with state, size and age; --pulls asks GitHub about pull requests
eva work copies remove --finished                # remove the finished ones
eva work copies remove <COPY_ID> [--yes]         # remove one; --yes also when something in it would be lost
eva work copies undo <COPY_ID>                   # bring a removed copy back
eva work copies cleanup [off|ask|auto] [--days <N>] [--branches yes|no]  # show or choose what happens with finished copies
```

The commands for one session were called `eva session` before. That name still works.

`eva work attach` shows the session as a conversation: your messages, the answers, each [step](#steps-changes-and-questions) with its question, and at the end of a turn **Done** or **Waiting for you**. The answer of Eva Native appears while it is written; its last words wait a moment, until it is sure that they are not the beginning of a secret. Enter sends a message; while a turn runs, it waits for the end of that turn. The [commands and keys](#commands-and-keys-of-a-conversation) are those of a chat, and the list shows only what the agent of the session can do. Files and Ctrl+V do too, in sessions of Eva Native that work in the project, and `@` finds its files. Esc stops the running work. Ctrl+C or Ctrl+D leaves, and the work goes on. With input from a pipe, each line is a message or one of the older words such as `allow`, `deny`, `answer` and `quit`.

With `--wait`, `eva work start` and `eva work send` wait for the end of the turn and print the answer. `--json` prints one object: `session_id`, `status`, `answer`, and where they apply `refused`, `waits_for` and `error`. Exit code `0`: done. `5`: a step was not allowed. `7`: the session waits for a yes or an answer, see `eva work show`. `1`: it failed. Ctrl+C ends only the waiting (`130`).

`eva work show` also tells the tokens of a session with Codex or Claude Code, and the cost when Claude Code names one. With a plan it is no bill.

For an OMP preset, the first model is the default. Repeat `--role` once per
additional role. Use model IDs available to OMP on the computer running the
session. The names above are examples. In **Models → New preset**, choose
**Add a role** for each assignment and review the list before saving.
OMP resolves roles you leave out. A role is a choice for OMP to use when
needed. Saving a preset does not start workers or change sign-ins, tools or
approval settings.

OMP can use the `plan` role in its own terminal. Work talks to OMP through
RPC. In OMP 19.8.14, turning on plan mode over RPC keeps the main model.
Check the model shown for the session before relying on a separate planner.

In **Models**, search by preset, provider or model ID. Pick **Use in Chat** for a
draft or set a default for new OMP projects. **Transfer setup** uses the same
file as the CLI. Imports preserve existing presets. API model choices need a
matching provider and account name. Models chosen for an agent need an agent with
the same name. The preview lists the providers, accounts and plugins that are
missing. Reconnect sign-ins and tools on the new computer. Keys, server addresses,
Google Cloud projects, permissions and installed software stay on the original machine.

With a project and `--harness eva`, project files, commands and conversation
history are on by default (`--project-tools` is still accepted). Add
`--messages-only` to start an Eva Native session without project file or command
access. Choose `--preset lane:ID` for a ready direct model or
`--preset agent-default` for a compatible Native default. Project tools cannot
run in an OS sandbox or with the advisor. Check the [access options](work.md).

Use `eva work start PROJECT --connection default --preset NAME --saved-tools` for
the project's [OMP plugin list](work.md#choose-plugin-tools-for-omp-work).
Use `--connection ID` instead of `--connection default --preset NAME` for a shared
API or local model account. Eva rechecks access and pins the model for this session.
With `--connection default` OMP keeps all its own tools, and `--advisor` and
`--worktree` work. Add `--only-saved-tools` to leave just read, write, edit and the list.

An explicit `--trust` applies to this session. Add `--remember` to save ordinary
launch settings for the project's **Start now**. Without `--trust`, add `--once`
to try a different preset or account without changing the project's settings.
The session keeps its history.

Use `eva work start demo-repo --harness eva --project-tools --trust read-only --once "Explain how the tests work"` to inspect a project without edits, commands, apps, web access or delegation. Sensitive reads can still ask. **Read only** requires Eva Native with project tools and applies even when this computer is at Turbo.

`eva work start PROJECT --yolo` is shorthand for `--trust turbo`. It requires
Turbo on the computer and grants **Allow everything** for this session only.
You cannot save it with `--remember`. Agent permission checks still apply.

In an attached Work session, use `/mode status` to see the current access or
`/mode` (also `/permissions`) to choose from the agent’s supported modes.
In a non-interactive attachment this shows the status only. The command stays
in Eva; the agent does not receive it as a prompt. `/new` asks before reusing
broader permissions. In Native Work, `/mode ask` means **Ask for everything**
(`--trust strict`); `/mode changes` means **Ask for changes** (`--trust ask`).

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
The Work hub shows the saved account ID. Use `eva work show <SESSION_ID>` to check
which account a session uses.

OpenRouter connections require a supported OMP or FreeHand installation, the default preset,
Advisor off and a project without an OS sandbox. FreeHand runs commands without asking
and requires Turbo with `experienced_engineer`. Eva keeps your existing approval and
sandbox settings. Use Agent default for incompatible sessions or slash commands.

`--trust` sets how often Eva asks: `strict` (Ask for everything), `ask` (Ask for changes), `edits` (Accept edits) or `experienced_engineer` (works on its own inside the project and asks only for risky steps). `ask`, `edits` and `experienced_engineer` need the Balanced level. Left out, a session uses the project's saved profile, else `experienced_engineer` at Balanced and Turbo and `strict` at Safe. These defaults apply to Eva Native and OMP even without a second model. See [docs/safety.md](safety.md#work-session-policy-engine).

### `eva sessions`, `eva resume` and `eva stop`

`eva sessions` shows conversations in this folder first. It groups `eva run` tasks at the end.
Use `eva resume` with the short ID (at least four characters), the full ID or words from the name.
The short ID works from other folders too. Type to filter the list, press Enter to open a chat
or press Delete or **d** to put it away. Press **u** to undo.

When you use `eva run --session` or `eva chat --local --session` from another folder, Eva
works in the folder saved with the chat. If that folder has moved, use `--workspace` to
choose its new location. Eva checks the new folder before working there. Permissions for
a different folder do not carry over. Continuing a chat with `eva run` leaves it in the chat list.

Eva puts away conversations after 14 days without use and runs after 3 days.
You can change the setting with `chats.put_away_after`. Pinned conversations, active work and
questions waiting for you stay visible. A chat you put away is still saved and searchable.

`eva sessions --clean` lists old local chats, their age and their size. The default age is
30 days. Only `y` or `yes` at a terminal confirms deletion. Eva checks the files again and
skips chats that changed, are pinned, are in use or were restored within that time. Deletion is permanent.

In a supported folder chat or terminal run, press Ctrl+B to move the work to the local Eva
service. Type `/background` in a chat for the same action. It needs a saved project without
an OS sandbox. Extra folders, temporary permissions and active plans or goals can prevent a
transfer. Use `eva resume` to see the work or `eva stop` to end it.

```sh
eva sessions                         # list with short IDs, this folder first
eva sessions --all                   # include folded runs and put-away conversations
eva sessions --clean [--older-than 30d]  # show old files with size, ask once, delete
eva resume                           # choose from a list
eva resume ID                        # open by short ID (4+ chars) or words of the name
eva stop [ID]                        # end a background conversation (ID optional if only one)
```

When Eva cannot be asked, the command says why, and only the chats kept by the terminal are listed. In a pipe, each line has the full ID, the title and a few details. With `--json`, `sessions` holds the terminal chats (also those from `eva import` or `eva history carry`), `chats` and `work` the ones of the running Eva. `eva resume` needs a terminal.

### `eva history`

Read earlier sessions kept by other agent tools on this computer (`OMP`, `Pi`, `Claude Code`, `Codex`, `opencode`, `Hermes`) strictly read-only. `--all` shows those of every folder, 50 at a time. An ID is found in every folder. A session that its own program still has open is marked **Running**, and `resume` names no command for it. See [Bringing chats along](bringing-chats-along.md).

```sh
eva history [FOLDER] [--harness <NAME>] [--words <WORDS>] [--limit <N>]
eva history --all [--harness <NAME>] [--words <WORDS>] [--before <ID>] [--limit <N>]
eva history list [FOLDER] [the same options]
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

List saved plugin accounts, browse the plugin catalogue, inspect MCP tools, test readiness, show and change what an app may do and who may use it, switch accounts on or off per coding agent, and store account secrets in your operating system's credential vault (or owner-only `<EVA_HOME>/plugin-secrets.json` fallback on headless servers). See [Plugins](plugins.md).

```sh
eva plugins
eva plugins list
eva plugins catalogue [WORD]
eva plugins add <SERVICE> <ACCOUNT> [--field KEY=VALUE]
eva plugins remove <NAME>
eva plugins remove <SERVICE> <ACCOUNT>
eva plugins tools <ACCOUNT>
eva plugins test <ACCOUNT>
eva plugins enable-native
eva plugins omp-folders <ACCOUNT> on|off
eva plugins enable <ACCOUNT> <HARNESS>
eva plugins disable <ACCOUNT> <HARNESS>
eva plugins allow <ACCOUNT> [WHAT...]
eva plugins ask <ACCOUNT> [WHAT...]
eva plugins off <ACCOUNT> [WHAT...]
eva plugins who <ACCOUNT> [AGENT... | --all]
```

`allow`, `ask` and `off` are the three words of [the page of an app](plugins.md#what-an-app-may-do). `<WHAT>` is `reads`, `changes`, `deletes` (all that deletes, sends or pays), or the name of one or more tools. `eva plugins tools` asks the app for its tools and shows the same three groups.

`eva plugins who mail` says which of your agents may use an app, `eva plugins who mail Reader` gives it to Reader alone, and `--all` opens it to every agent whose settings allow it. This is **Who** in Plugins. It needs the running Eva, and an agent cannot change it.

Example output (`eva plugins catalogue`, first entries):

```text
github               GitHub                                            Repositories, issues, pull requests and Actions on GitHub.com.
gitlab               GitLab                                            Projects, merge requests, issues and pipelines on gitlab.com or a GitLab you host.
linear               Linear                                            Issues, projects and comments in Linear.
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

For charts, tables, drawings and PDFs alone, use `eva mcp visuals`. It offers
`eva_create_visual` without access to files, programs or connections. The same
tool is built into `eva mcp serve`. See [visual replies](batteries.md#make-a-chart-picture-or-pdf)
and [automatic OMP discovery](plugins.md#automatic-discovery-in-the-terminal).

Use `eva mcp visuals --images` to include `eva_generate_image` for an external
agent. The owner must first [choose an image provider](batteries.md#choose-an-ai-image-model)
and enable MCP. The tool can use subscription quota or incur cloud charges.

For plan drafts alone, use `eva mcp planner` over standard input and output.
It exposes only `eva_work_plan`. Run `eva mcp planner --skill` to print the
companion guide. See [assistant setup](agent-workspaces.md#connect-hermes-openclaw-or-omp).

Connect an app or a tool server to Eva from an address, a command, JSON or a name:

```sh
eva mcp add https://example.com/mcp
eva mcp add npx -y demo-server
eva mcp add --name Work Linear
eva mcp add --yes < servers.json
eva mcp remove <NAME>
```

Eva shows what it understood and asks before it contacts or starts the server. It asks for a missing key without showing what you type. When a server offers a sign-in with the browser, Eva prints the page to open. For the apps of the catalogue that [offer one](plugins.md#connect-an-app-or-server-in-one-step), such as Linear and Notion, Eva asks that first and takes a key when you answer no. Then it lists the tools and shares the app with every agent whose settings allow apps. An app of the catalogue reads alone and asks before changes. For another server Eva asks before each tool. Put Eva's own options before the text, because everything after it belongs to the server's command: `--name <NAME>` names the connection, `--pick <NUMBER>` takes one server when the text holds several, `--yes` skips the question and is needed in a script, and `--json` prints the result as JSON. The box in **Plugins** does the same; see [Connect an app or server in one step](plugins.md#connect-an-app-or-server-in-one-step).

Serve Eva's workspace tools and connected plugins over MCP stdio (`eva mcp serve`) for FreeHand or any other local MCP client. Writes newline-delimited JSON-RPC 2.0 responses to stdout and diagnostics to stderr.

```sh
eva mcp serve [--workspace <DIR>] [--plugins <all|none|ID...>] [--read-only]
```

The full server includes `eva_work_plan`, project and run commands, memory, web, skills and federated app tools. Passing `--read-only` removes and refuses mutating tools. Eva does not ask in the other program, so an app works there only when all your agents may use it. A tool that changes something must also be allowed for that app in **Plugins**, and My Chrome is never offered. The project, run, memory and space tools need a running Eva. When she refuses one, the program hears her reason. When she got a change and did not answer in time, it is not sent again: look whether it was done. When talking to the daemon over Streamable HTTP, `POST /api/local/mcp` also provides question, checklist and file tools. See [Newer API](api-newer.md#eva-mcp-server).

Built-in single-purpose MCP servers over stdio:

- `eva mcp browser`: serve browser checks for a local web app in an isolated Chromium profile.
- `eva mcp github`: serve read-only GitHub CLI checks for one saved login and repository.
- `eva mcp inbox <PROVIDER>` serves read-only inbox previews for an account launched by Plugins. Providers are `gmail-read`, `gmail-imap-read`, `outlook-read` and `icloud-read`. See [Accounts](plugins.md#add-mail-and-slack-accounts).
- `eva mcp notion`: serve read-only Notion CLI checks for one saved workspace and page.
- `eva mcp neptune`: run the installed NeptuneMemory server for one registered graph alias.
- `eva mcp firecrawl-local`: read public web pages with the Firecrawl Local adapter installed from Plugins.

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
eva 0.32.0
```
