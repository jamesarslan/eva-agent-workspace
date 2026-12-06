# Privacy and security

Eva is designed to run on your own computer with local-first defaults and no hidden outbound traffic. For what the harness may do without asking and what requires approval, see [Safety](safety.md).

## What is stored where

By default, Eva keeps its files inside `EVA_HOME` (which defaults to `~/.eva-runtime` when `EVA_HOME` is unset):

| Location | Contents |
|---|---|
| `<EVA_HOME>/eva.toml` | Daemon configuration (`eva-d`), including `[[lanes]]`, bind address, and optional integrations. |
| `<EVA_HOME>/eva.db` | SQLite database holding chat threads, messages, approvals, and routine records. |
| `<EVA_HOME>/settings.toml` | CLI harness provider, model, and web-reader settings (`eva settings`; never stores API keys). |
| `<EVA_HOME>/packs.json` | Record of installed packs and which files each pack owns (`eva packs`). |
| `<EVA_HOME>/integrations.json` | Saved plugin account metadata and non-secret fields (`eva plugins`; never stores secrets). |
| `<EVA_HOME>/models/` | Local model files downloaded with `eva models` or `eva packs`. |
| `<EVA_HOME>/run/eva.sock` | Optional local Unix domain socket created with mode `0600` for local health and evidence checks. |
| `<EVA_HOME>/secrets.env` | Optional file read by `eva-d` at startup for `EVA_API_BEARER_TOKEN` if not set in the environment. |
| OS credential vault | Plugin API keys and account secrets stored by `eva-plugins` (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows). |
| Browser `sessionStorage` | The web UI access token, cleared automatically when you close the browser tab. |
| Browser `localStorage` | Only the appearance preference (`eva.theme`: `system`, `light`, or `dark`). |

`eva doctor` checks that `<EVA_HOME>` is not readable by other local accounts (`chmod 700`).

## What leaves your computer, and when

- **Default startup**: `eva-d` binds to `127.0.0.1:4310` (loopback only). `eva endpoints` scans loopback ports only unless you pass an explicit address.
- **Web interface**: All HTML, CSS, and JavaScript files are embedded in the binary (`crates/eva-web`). The server sends a strict Content Security Policy (`default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'`), with no external fonts, scripts, or telemetry.
- **Remote model lanes**: Prompts leave the machine only when you configure and enable a non-loopback `openai` lane, a `vertex` lane, or a `cli` lane that calls a remote service.
- **Remote machines**: SSH connections happen only to targets you explicitly add and check with `eva machines`.
- **Web reading**: When a model uses `read_page` (or `search_web` with a configured reader service), Eva fetches only public `http://` and `https://` addresses and refuses loopback and private-network addresses. Pass `--no-web` in `eva chat` or `eva run` to disable web tools. See [Web reading](web-reading.md).
- **Optional integrations**: Telegram, external connectors, and Cloudflare Access email checks are disabled by default and only active when configured in `eva.toml`.
- **Session history**: `eva history` and `eva import` read existing agent histories and user-downloaded ChatGPT/Claude exports strictly read-only on disk; nothing is uploaded.

## Vendor sign-ins and the system vault

- **Vendor CLIs keep their own sign-ins**: Tools such as Claude Code, Codex, Antigravity, and `gcloud` use the sign-in already on your machine. Eva runs each vendor's unmodified command-line tool and never reads, copies, proxies, or stores vendor subscription tokens.
- **System credential vault**: Plugin secrets are stored in your operating system's credential store via `eva-plugins`. Where a platform vault enforces a per-entry size limit (such as Windows Credential Manager's 2560-byte UTF-16LE limit), `eva-plugins` splits and verifies entries automatically rather than falling back to plain text on disk.

## Web access token and local socket

`eva-d`'s HTTP API always needs a sign-in token. `eva setup` creates one and stores it in `<EVA_HOME>/secrets.env` (it is never printed; `eva setup token --copy` puts it on the clipboard). You can also set `EVA_API_BEARER_TOKEN` in the environment before starting `eva-d`. With no token set, every protected route is refused:

- Every `/api/*` route checks `Authorization: Bearer <token>` using constant-time byte comparison.
- `/api/health` and the `/app/` static shell stay reachable without a token so the browser can load the sign-in form and prompt you for the token.
- The local Unix socket (`<EVA_HOME>/run/eva.sock`, permissions `0600`) handles local health and evidence checks without requiring a bearer token, relying on filesystem ownership instead.

## Sensitive folders in Workbench runs

When `eva-d` watches Workbench runs, `[runs].private_folders` in `eva.toml` defaults to `["backup", "dump", "secret", "credential", "private", "=sql"]`. Files inside matching subfolders are kept on the server and never sent to the browser.
