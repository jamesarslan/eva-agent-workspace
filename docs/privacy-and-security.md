# Privacy and security

Eva runs on your own computer. What she sends out, and when, is listed below. For what the harness may do without asking and what requires approval, see [Safety](safety.md).

## What is stored where

By default, Eva keeps its files inside `EVA_HOME` (which defaults to `~/.eva-runtime` when `EVA_HOME` is unset):

| Location | Contents |
|---|---|
| `<EVA_HOME>/eva.toml` | Daemon configuration (`eva-d`), including `[[lanes]]`, bind address, and optional integrations. |
| `<EVA_HOME>/eva.db` | SQLite database holding chat threads, messages, approvals, routine records, and which sessions your computers started on each other. |
| `<EVA_HOME>/chat-files/` | Files sent in chats, such as images, PDFs, videos and texts. Deleted with their chat. |
| `<EVA_HOME>/work-files/` | Files sent to Work sessions of Eva Native. Deleted with their session. |
| `<EVA_HOME>/settings.toml` | CLI harness provider, model, and web-reader settings (`eva settings`; never stores API keys). |
| `<EVA_HOME>/packs.json` | Record of installed packs and which files each pack owns (`eva packs`). |
| `<EVA_HOME>/integrations.json` | Saved plugin account metadata and non-secret fields (`eva plugins`; never stores secrets). |
| `<EVA_HOME>/models/` | Local model files downloaded with `eva models` or `eva packs`. |
| `<EVA_HOME>/run/eva.sock` | Optional local Unix domain socket created with mode `0600`. The commands of `eva` and the tools of `eva mcp serve` reach Eva through it. |
| `<EVA_HOME>/chatgpt/` | [Eva's own ChatGPT sign-ins](#vendor-sign-ins-and-the-system-vault), one private file for each account. Only there when you signed in with `eva chatgpt` or on the page. |
| `<EVA_HOME>/secrets.env` | Optional file read by `eva-d` at startup for `EVA_API_BEARER_TOKEN` if not set in the environment. |
| `<EVA_HOME>/run/app`, `<EVA_HOME>/run/notices-paused-until` | Where the Eva app is on this Mac, and until when its notifications are paused. |
| `~/Library/WebKit/dev.eva.app`, `~/Library/Caches/dev.eva.app`, `~/Library/Preferences/dev.eva.app.plist` | What macOS keeps for the window of the Eva app: display choices, as in a browser, and its size and place. |
| OS credential vault | Plugin API keys and account secrets stored by `eva-plugins` (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows). |
| Browser `sessionStorage` | The web UI access token, the titles and IDs of up to 60 things [mentioned with `@`](web.md#use-another-chat-in-a-message) in this tab, and [unfinished forms](web.md#unfinished-forms) such as task text, agent instructions, folder paths, computer addresses and answers. This tab only: cleared when you close it, and mentions and unfinished forms also when you sign out. After a reload, forms older than a day are not used. Password, key and code fields are left out, and so are the secrets Eva recognizes in other text. She cannot recognize every secret. |
| Browser `localStorage` | Display choices for this browser, such as `eva.theme`, `eva.palette`, `eva.level` the companion (`eva.studio.pet`), the open panels of Chat (`eva.studio.panes`) and which agents and computers are folded. |

`eva doctor` checks that `<EVA_HOME>` is not readable by other local accounts (`chmod 700`).

## What leaves your computer, and when

- **Default startup**: `eva-d` binds to `127.0.0.1:4310` (loopback only). `eva endpoints` scans loopback ports only unless you pass an explicit address.
- **Web interface**: All HTML, CSS, and JavaScript files are embedded in the binary (`crates/eva-web`). The server sends a strict Content Security Policy (`default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'`), with no external fonts, scripts, or telemetry.
- **Remote model lanes**: Prompts leave the machine only when you configure and enable a non-loopback `openai` lane, a `vertex` lane, or a `cli` lane that calls a remote service.
- **The judge of Smart**: with an OpenRouter account or Google Vertex AI with the Google Cloud sign-in (an API key of Google does not turn it on by itself), or a key for the Gemini API after `eva judge flash-lite`, Eva asks a small second model there about some steps in Smart. It gets what you wrote in the conversation, the command and a script that the agent wrote when the command starts it, with a neutral path in place of the project folder, and Gemini also the answer that ends a turn. Steps with a key are not sent. When your model runs on a computer of yours, a hosted judge gets nothing until you say `eva judge private on`. Muse Glimmer 1.5 30B on your own server judges for itself, and nothing leaves that server. `eva judge off` turns it off. See [Smart and its judge](safety.md#smart-and-its-judge).
- **Other computers**: SSH connections happen only to computers you add under **Computers** or with `eva machines`. **Look for computers** reads your own SSH settings and the list of Tailscale on this computer when you press it. Eva does not search the network.
- **A password for another computer**: goes to OpenSSH once, through a private socket, to add Eva's own key there. It is written down nowhere. See [Where the password goes](machines.md#where-the-password-goes).
- **Another Eva of yours**: after a check has reached a saved computer, or when you choose **Look for Eva** on its card, Eva looks whether it has an Eva of its own. If so, she asks it over SSH for names, titles and states while a page of Eva is open and visible. **Leave out of this list** ends that. The last answer, with the titles of the chats there, stays in the database of this Eva. The text of a chat there is only shown and not kept. Copying an agent sends its texts, skills and routines after you confirm. Notes, keys and sign-ins are never sent. See [Computers](machines.md#another-eva-on-a-saved-computer).
- **The Eva of another computer, opened here**: your browser or the Mac app talks to it through an SSH connection that this Eva holds. The sign-in and the messages stay out of the files of this computer. See [what is kept](safety.md#the-eva-of-another-computer).
- **Work on another computer of yours**: a message, a command or an answer goes there over SSH when you send it, or when you let an agent here do it. What the agent there says comes back the same way, and Eva takes known secrets out before it leaves that computer. While a chat here waits for a result, Eva asks that computer now and then for at most a day, also when no page is open. See [Work on your other computers](other-computers.md).
- **Your computers and the model**: when you name a computer in a message, or the agent looks which there are, the model reads its names, system, agent programs and up to five project names, and never its address. This goes to the provider of the model that answers. A message that names none tells it nothing about your computers.
- **Look back after work**: Eva Native sends a finished conversation once more to the same model, so that it can keep what it learned in a skill of its own. The texts stay in `<EVA_HOME>/skills`. Turn it off under **Skills → Eva learns by herself**. See [what it sends](agent-workspaces.md#skills-that-eva-writes-herself).
- **Web reading**: When a model uses `read_page`, Eva fetches only public `http://` and `https://` addresses and refuses loopback and private-network addresses.
- **Web search**: When a model uses `search_web`, the words of the search go to your own search service or, without one, to a free one: DuckDuckGo, Parallel, Keenable or Exa. Settings → **Web search** limits this to your own service or turns it off. Pass `--no-web` in `eva chat` or `eva run` to disable web tools. See [Web reading](web-reading.md).
- **Skills**: The Skills page and Eva Native ask GitHub, ClawHub and skills.sh only after you search there or ask for a skill. They get the search words. See [Install and clean up skills](agent-workspaces.md#install-and-clean-up-skills).
- **Optional integrations**: Telegram, external connectors, and Cloudflare Access email checks are disabled by default and only active when configured in `eva.toml`.
- **Servers in OMP's list**: when OMP's own `mcp.json` names tool servers on the internet, a running Eva asks each about every ten minutes whether it answers, with the headers that this file holds for it. No model takes part. `probe_enabled = false` under `[connectors]` in `eva.toml` turns it off.
- **Session history**: `eva history` and `eva import` read existing agent histories and user-downloaded ChatGPT/Claude exports strictly read-only on disk; nothing is uploaded.

## Vendor sign-ins and the system vault

- **Vendor CLIs keep their own sign-ins**: Tools such as Claude Code, Codex, Antigravity, `gcloud` and the other coding agents keep their own sign-in on your machine. `/login` can offer a vendor's install command after one yes and open that program's own login in your terminal. Eva runs each vendor's unmodified command-line tool, never reads, copies, proxies, or stores the token of such a program, and never pretends to be one. A Claude plan answers only through Claude Code, a Google AI plan only through Antigravity, and a Grok plan only through Grok's own program.
- **One sign-in of Eva's own: ChatGPT.** OpenAI publishes "Sign in with ChatGPT" for open-source apps that run on a person's own computer. If you [choose it](agent-sign-ins.md#sign-in-with-chatgpt-in-eva-herself), Eva registers at OpenAI under the name Eva and gets a token of her own.
  - **What she asks for:** who you are (name and e-mail address), to stay signed in, and to use the models of your plan. You can say no to the plan.
  - **What she keeps:** one private file for each account in `<EVA_HOME>/chatgpt/`, readable only by your user account (`0600` on Unix; on Windows the rights of your user folder apply). It holds the tokens, your e-mail address and the ID that OpenAI gave this Eva. A random name for this computer lies beside it.
  - **Where it goes:** to OpenAI's sign-in service and to `api.openai.com`, and nowhere else. It is not part of logs, of `eva preset export`, of copies of the setup or of what another computer gets. Eva gives it to no other program or agent. Each computer signs in for itself. A copy that you make of the whole data folder has it too, so keep such a copy private.
  - **How it ends:** `/logout chatgpt` or `eva chatgpt sign-out <name>` ends it at OpenAI and deletes the tokens here. You can also disconnect Eva in ChatGPT's settings. A renewed sign-in lasts at most 30 days without use.
- **System credential vault**: Plugin secrets are stored in your operating system's credential store via `eva-plugins`. Where a platform vault enforces a per-entry size limit (such as Windows Credential Manager's 2560-byte UTF-16LE limit), `eva-plugins` splits and verifies entries automatically rather than falling back to plain text on disk.

## Web access token and local socket

`eva-d`'s HTTP API always needs a sign-in token. `eva setup` creates one and stores it in `<EVA_HOME>/secrets.env` (it is never printed; `eva setup token --copy` puts it on the clipboard). You can also set `EVA_API_BEARER_TOKEN` in the environment before starting `eva-d`. With no token set, every protected route is refused:

- Every `/api/*` route checks `Authorization: Bearer <token>` using constant-time byte comparison.
- `/api/health` and the `/app/` static shell stay reachable without a token so the browser can load the sign-in form and prompt you for the token.
- The local Unix socket (`<EVA_HOME>/run/eva.sock`, permissions `0600`) needs no token: only programs of your own user account can open it. It serves what `eva` and `wb` on this computer need: health and evidence checks, projects, the model order and the run route, your other computers and the code for a phone. For the tools of [`eva mcp serve`](commands.md#eva-mcp) it also lists runs, starts and answers them, searches and saves notes and saves a space. Everything else is not there. A program that one of Eva's agents started [can change nothing more](safety.md#only-a-person-changes-eva) here than with the token.

## The Eva app and permissions on a Mac

- The app reads the token from `secrets.env` and gives it only to the page at its own Eva's address on this computer. It is in no address and no log. Every other link opens in your browser.
- Notifications about something that waits name the place and never what is asked, because a locked screen can show them.
- An approval cannot be given in a notification. It only has **Open**.
- `POST /api/this-computer/permissions/ask` works only for a signed-in page on this computer. A phone or another computer can read the states and change nothing.
- Eva can show a question of macOS or open the right page of System Settings. Only you can answer it.
- A page in the app gets the microphone only when it is Eva's own page in that window and you have just pressed a key or the mouse there. It never gets the camera. The title bar says "Listening" as long as a page listens.
- When the Mac itself writes down what you say, it happens on the Mac. A language that macOS would send to a server is not used. macOS downloads a language from Apple only after you press **Get it**.

## What you say

- The microphone opens only after you press it in a message box. Loading a page opens and asks nothing.
- The sound goes to the Eva whose page is open, or stays on your Mac. Eva has no cloud service for speech. Only a `speech_url` of yours in `eva.toml` that names another computer makes her send it on, to that computer. See [Speaking to Eva](voice.md).
- Speech models run on your own computer. Eva downloads one only after you press **Get it** or run `eva voice setup`.
- The page and Eva hold the sound in memory until the words stand in the box. Neither writes the sound or the words to a file or a log. The words stay in the box as a draft, like typed ones.
- Spoken words are only text in the box. They answer no question and no approval.

## Sensitive folders in Workbench runs

When `eva-d` watches Workbench runs, `[runs].private_folders` in `eva.toml` defaults to `["backup", "dump", "secret", "credential", "private", "=sql"]`. Files inside matching subfolders are kept on the server and never sent to the browser.
