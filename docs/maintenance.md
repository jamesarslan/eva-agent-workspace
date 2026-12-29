# Operations, upgrades, and maintenance

This guide covers day-2 operations for Eva (`eva`, `eva-d`, `wb`, and `eva-evals`): checking for updates safely, upgrading and rolling back across every install method, backing up and migrating `EVA_HOME`, rotating `EVA_API_BEARER_TOKEN`, and diagnosing service issues.

For initial installation and hosting topologies, see [Hosting](hosting.md), [Setup and service](setup-and-service.md), and [Privacy and security](privacy-and-security.md).

## Checking for updates safely

For a Windows x64 workspace installed with Setup or in the usual per-user
`Programs\Eva` folder, finish any active work and run **`eva update`**. Eva checks
the latest public GitHub release. If it is newer, Eva downloads the matching
Setup file over HTTPS and checks its length and SHA-256 against the GitHub
release asset. Setup continues in its own window so the terminal can release
`eva.exe`. Wait for Setup to finish, then run `eva --version`.

Windows builds through 0.29.0 only print instructions. Run the new Setup file
once to get the updater. For a source build, another package manager or a
different platform, follow the instructions printed by `eva update`.

| Command | What it does |
| --- | --- |
| `eva update --check` | Check GitHub over HTTPS without installing anything |
| `eva update --check --json` | Return the check as JSON |
| `eva update --json` | Show local version, platform and install method offline |

A custom metadata URL works only with `--check --source <https-url>`. Eva never
runs a download from a custom feed or installs updates in the background.

### Windows says access is denied

If Setup reports error 5, **cancel instead of skipping a file**. Close Eva
commands, quit Eva beside the clock and retry Setup. If another program still
holds a file, restart Windows and quit Eva before retrying. Check that you can
write to the installation folder. Your chats and settings are in a separate
data folder.

If the version still looks old, run `Get-Command eva -All` in PowerShell.
The first path wins. Compare `eva --version` with
`& "$env:LOCALAPPDATA\Programs\Eva\eva.exe" --version`. A separate Cargo copy
has its own version.

## Upgrading and instant rollback

After upgrading or rolling back binaries, restart the daemon so the running `eva-d` matches the `eva` CLI. `eva service status` warns you if the running daemon reports a different version than the CLI.

Before you upgrade, [copy the data folder](#creating-a-consistent-backup). An older version with that copy is the safe way back. It can also open the newer data, but then [some choices do not hold](#going-back-with-newer-data).

> **Upgrading from 0.11 to 0.12 or later:** Eva now starts runs only in allowed folders: your main project, the scratch folder, the folders of switched-on projects, and folders listed under `[workbench] run_folders`. If you start runs anywhere else, list those folders first. See [Upgrading from 0.11](server.md#upgrading-from-011).

### Windows installer and Linux packages

- **Windows:** run the setup file of the new version. It ends the Eva it replaces, keeps your data and starts her again with the same data folder. To go back, run the setup file of the older version.
- **Debian, Ubuntu:** `sudo apt install ./eva_<version>_amd64.deb`, then `eva service restart`.
- **Fedora:** `sudo dnf install ./eva-<version>-1.x86_64.rpm`, then `eva service restart`.

To remove Eva on Windows, open **Settings → Apps → Installed apps → Eva → Uninstall**. It names the data folder, which stays. On Linux run `eva setup remove` first, so nothing starts any more, then `sudo apt remove eva` or `sudo dnf remove eva`. On a Mac run `eva setup remove`, quit Eva and move the app to the Trash. The links in `~/.local/bin` stay until you delete them. The data folder stays in every case, unless you add `--delete-data`.

### Native bundles (`install.sh` / `install.ps1`)

Release bundles install `eva`, `eva-d`, `wb`, and `eva-evals`, and on a Mac `eva-ears`, into `~/.local/bin` on Linux/macOS or `%LOCALAPPDATA%\Programs\Eva` on Windows. Both `install.sh` and `install.ps1` verify `SHA256SUMS` before copying files and save every replaced binary next to the new one with a `.previous` suffix.

**Upgrade on Linux and macOS**

Download the archive and `SHA256SUMS` from the same release into an empty folder.
Check the archive there. Continue only if its name appears with `OK`.

```bash
if [ "$(uname -s)" = Darwin ]; then
  shasum -a 256 --check --ignore-missing SHA256SUMS
else
  sha256sum -c SHA256SUMS --ignore-missing
fi
```

Replace the version, system and processor in the commands below with the ones in the archive name.

```bash
tar -xzf eva-<version>-<os>-<arch>.tar.gz
cd eva-<version>-<os>-<arch>
./install.sh --dry-run
./install.sh
eva service restart
eva service status
```

**Instant rollback on Linux / macOS:**

```bash
eva service stop
for bin in eva eva-d wb eva-evals eva-ears; do
  if [ -f "$HOME/.local/bin/${bin}.previous" ]; then
    mv -f "$HOME/.local/bin/${bin}.previous" "$HOME/.local/bin/${bin}"
  fi
done
eva service start
eva service status
```

**Upgrade on Windows (PowerShell)**

Quit Eva from the system tray and close any open Eva terminals first. Compare the
hash with the entry for your ZIP in the release's `SHA256SUMS` before extracting it.

```powershell
Get-FileHash -Algorithm SHA256 .\eva-<version>-windows-x86_64.zip
Expand-Archive .\eva-<version>-windows-x86_64.zip .
Set-Location .\eva-<version>-windows-x86_64
.\install.ps1 -DryRun
.\install.ps1
eva service restart
eva service status
```

**Instant rollback on Windows (PowerShell):**

```powershell
eva service stop
$binDir = Join-Path $env:LOCALAPPDATA 'Programs\Eva'
foreach ($bin in @('eva.exe', 'eva-d.exe', 'eva-tray.exe', 'wb.exe', 'eva-evals.exe')) {
  Move-Item -Force (Join-Path $binDir "$bin.previous") (Join-Path $binDir $bin)
}
eva service start
eva service status
```

### Cargo / source builds

To upgrade from a Git checkout at a release tag:

```bash
git fetch --tags
git checkout v<version>
cargo build --release --locked
```

Copy the rebuilt binaries from `target/release/` (`eva`, `eva-d`, `wb`, `eva-evals`, and on a Mac `eva-ears`) into your bin folder (or keep `*.previous` copies first), then run `eva service restart`. To roll back, check out the previous tag, rebuild with `--locked`, and restart.

### Docker Compose

**Upgrade:**

```bash
docker compose pull
docker compose up -d
curl -fsS http://127.0.0.1:4310/api/health
```

**Rollback:**

Pin the `image:` field in `docker-compose.yml` to the previous release tag or immutable digest (for example `ghcr.io/jamesarslan/eva-agent-workspace:0.24.1` or `ghcr.io/jamesarslan/eva-agent-workspace@sha256:...`), then run:

```bash
docker compose pull
docker compose up -d
curl -fsS http://127.0.0.1:4310/api/health
```

The `/data` volume (`eva-data`) is preserved across container recreations.

### VPS systemd user service

When running the hardened user unit from [deploy/vps/eva-d.service](../deploy/vps/eva-d.service):

```bash
# After verifying and installing the new binaries into ~/.local/bin
systemctl --user restart eva-d.service
systemctl --user status eva-d.service --no-pager
curl -fsS http://127.0.0.1:4310/api/health
```

To roll back, stop `eva-d.service`, move the `*.previous` binaries back into `~/.local/bin`, and run `systemctl --user start eva-d.service`.

### Going back with newer data

Eva 0.24.1 opens the data folder of a newer version too: chats, Work sessions, agents, notes and accounts are there. It does not know every later choice, and versions before it know fewer. To go back without the points below, stop Eva and use the copy from before the upgrade. What you did since then is not in it.

What is missing in 0.24.1:

- **Agents can change Eva again.** 0.24.1 does not look at the program behind a request.
- **There is no judge and no trust for folders.** In Smart the rules decide alone, and the hooks of a folder can run.
- **There is no Undo**, and no side bar with all computers.
- **Gemini with an API key** does not answer: 0.24.1 has no API keys for Vertex AI.
- **Recordings from the phone** are there again. If `retention_days` under `[recordings]` is above 0, 0.24.1 deletes older ones again.

What 0.24.1 does with later choices:

- **Accept edits** is not known: Eva asks for everything in such a Work session.
- **Routines do not start by themselves** when they run weekly, monthly, once, after another routine, when a page changes or when a file arrives. The list says **By hand**. Daily and weekday routines with more than one time do not start either. Do not edit such a routine there or switch it on or off: it can stay **By hand** in the newer version too. A routine with a model of its own is answered by the usual models.
- **Agents without internet can read web pages again.** To prevent it, set `enabled = false` under `[web]` in `eva.toml`. That turns the web off for every agent.
- **Apps with a limit are closed.** That is each app you turned off, gave to some agents or to one chat, or set to **Off** for some of its tools. If you open one there, every agent may use all of it. An app that other programs get only for reading is not handed to them there. Apps that 0.24.1 does not have, such as **My Chrome** and servers you added yourself, are missing.
- **After a change in Plugins of 0.24.1**, the closed apps stay closed in the newer version too. Choose again who may use them, which programs get them, and which tools are **Off**: until then those tools ask.
- **The next model takes over** when the first one cannot answer, also if you turned that off. A model of the ChatGPT plan in `eva.toml` is off. If `eva run` refuses the provider `chatgpt`, run `eva settings set model.provider local`.
- **Notes that a newer note replaced** are used again.
- **Allow everything** for one chat or session does not hold: 0.24.1 asks again.

The newer version finds the choices of agents and routines again when you come back to it.

## Backing up and migrating `EVA_HOME`

All Eva state lives under `EVA_HOME` (default `/home/user/.eva-runtime` on bare metal, `/data` in containers):

| Path inside `EVA_HOME` | Contents |
|---|---|
| `eva.toml` | Daemon configuration (`bind`, `chat_engine`, `[[lanes]]`, optional integrations). |
| `eva.db` | SQLite database (chat threads, messages, approvals, routines). |
| `factories/` | Factory definitions and run artifacts. |
| `skills/` | Installed local skills. |
| `settings.toml` | CLI harness provider, model, and web-reader settings (no API keys). |
| `packs.json` | Installed use-case packs and owned files. |
| `notes/` | Recordings from the phone that an older Eva took in. Eva no longer reads or deletes them, see [below](#old-recordings-from-the-phone). |
| `integrations.json` | Saved plugin account metadata (non-secret fields; secrets stay in the OS vault). |
| `secrets.env` | Optional `EVA_API_BEARER_TOKEN` file (must remain mode `0600`). |

### Old recordings from the phone

Eva 0.24.1 and older kept a recording in two places: the sound in `notes/` (or in the folder that `storage_dir` under `[recordings]` names), and its title, transcript and summary in `eva.db`. To delete all of them for good, make a backup if you are not sure, then delete that folder and empty the two tables with the `sqlite3` program:

```bash
EVA_HOME="${EVA_HOME:-$HOME/.eva-runtime}"
eva service stop
sqlite3 "$EVA_HOME/eva.db" "DELETE FROM recording_launches; DELETE FROM recordings; VACUUM;"
eva service start
```

`no such table` means that this Eva never had recordings. Chats that you started from a recording stay until you delete them.

### Creating a consistent backup

Always stop `eva-d` briefly before archiving `eva.db` so SQLite does not have open WAL writes during the copy.

**Bare-metal / VPS:**

```bash
EVA_HOME="${EVA_HOME:-$HOME/.eva-runtime}"
eva service stop
tar -czf eva-home-backup-$(date -u +%Y%m%dT%H%M%SZ).tar.gz -C "$EVA_HOME" .
eva service start
```

**Docker Compose:**

```bash
docker compose stop eva
docker run --rm -v eva_eva-data:/data:ro -v "$PWD":/backup debian:bookworm-slim \
  tar -czf /backup/eva-data-backup-$(date -u +%Y%m%dT%H%M%SZ).tar.gz -C /data .
docker compose start eva
```

Encrypt the archive (for example with `age` or `gpg`) before copying it off-host: `secrets.env` contains the daemon bearer token, and `eva.db` contains full conversation history.

### Migrating to a new machine

1. Install the same or newer Eva version on the target host.
2. Ensure `eva-d` is stopped on the target host, create `EVA_HOME`, and extract the backup archive into it.
3. Restore strict permissions before starting the daemon:
   ```bash
   chmod 700 "$EVA_HOME"
   [ -f "$EVA_HOME/secrets.env" ] && chmod 600 "$EVA_HOME/secrets.env"
   ```
4. If migrating into Docker, ensure `/data` is owned by UID/GID `10001:10001`.
5. Note that OS credential vault entries used by `eva-plugins` (Linux Secret Service, macOS Keychain, Windows Credential Manager) do not live inside `EVA_HOME`; re-add plugin secrets on the new host via `eva plugins`.
6. Start Eva (`eva service start` or `docker compose up -d`), run `eva doctor`, and verify `GET /api/health`.

## Rotating `EVA_API_BEARER_TOKEN`

`eva-d` reads `EVA_API_BEARER_TOKEN` once at daemon boot (from the process environment or `<EVA_HOME>/secrets.env`) and enforces fail-closed authentication on every `/api/*` route except `/api/health`. There is no unauthenticated hot-reload endpoint; clean rotation uses a fast restart or a PaaS rolling deploy.

Generate a fresh 32-byte random token:

```bash
NEW_TOKEN="$(openssl rand -hex 32)"
```

### Native / VPS (`secrets.env`)

Write the new token atomically with `0600` permissions, then restart the daemon (a restart completes in under a second):

```bash
EVA_HOME="${EVA_HOME:-$HOME/.eva-runtime}"
umask 077
printf 'EVA_API_BEARER_TOKEN=%s\n' "$NEW_TOKEN" > "$EVA_HOME/secrets.env.tmp"
mv -f "$EVA_HOME/secrets.env.tmp" "$EVA_HOME/secrets.env"
eva service restart   # or: systemctl --user restart eva-d.service
```

### Docker Compose

If you store the token in `/data/secrets.env`:

```bash
docker compose exec -T eva sh -c 'umask 077 && cat > /data/secrets.env.tmp && mv -f /data/secrets.env.tmp /data/secrets.env' \
  <<< "EVA_API_BEARER_TOKEN=$NEW_TOKEN"
docker compose restart eva
```

If you inject `EVA_API_BEARER_TOKEN` via Compose environment or `.env`, update the variable and run `docker compose up -d --force-recreate eva`.

### Cloud PaaS (zero-downtime rolling restart)

Platforms that support rolling deployments rotate the token with no dropped requests:

- **Fly.io:** `fly secrets set EVA_API_BEARER_TOKEN="$NEW_TOKEN"` (stages the secret and performs a rolling machine restart).
- **Render / Railway:** update `EVA_API_BEARER_TOKEN` in the service environment settings to trigger a rolling redeploy.

### Post-rotation verification

1. Confirm the daemon is healthy:
   ```bash
   curl -fsS http://127.0.0.1:4310/api/health
   ```
2. Confirm the old token is rejected with HTTP `401` and the new token succeeds against an authenticated `/api/*` route.
3. Reload open browser tabs so the web UI prompts for the new token (tokens are held in browser `sessionStorage` and cleared on tab close).

## Troubleshooting checklist

Run these commands in order when diagnosing an unhealthy install:

1. **Environment and permissions:**
   ```bash
   eva doctor
   ```
   Checks `EVA_HOME` permissions (`0700`), local tools, ports, and configuration sanity. Run `eva doctor --dry-run` to see what Eva can repair, and `eva doctor --fix` to repair it. If `eva.toml` is broken, Eva starts with [the last settings that worked](safety.md#when-evatoml-is-broken).
2. **Daemon status, port, and version match:**
   ```bash
   eva service status
   ```
   Confirms whether `eva-d` is answering `/api/health`, which `EVA_HOME` it serves, whether another copy of Eva is running on the machine, and whether `eva` and `eva-d` versions match.
3. **Recent daemon logs:**
   ```bash
   eva service logs -n 100
   eva service logs -f
   ```
4. **Remote SSH machines (if configured):**
   ```bash
   eva machines check
   ```
   Verifies OpenSSH connectivity and remote readiness without modifying remote hosts.
5. **Desktop shortcut issues:**
   ```bash
   eva shortcut --dry-run
   ```
   Previews the exact shortcut path, launcher script, and URL without modifying files. Use `eva shortcut --remove` to clean up stale shortcuts.

### Log locations by platform

| Platform | Primary log source | Fallback file |
|---|---|---|
| **Linux (systemd user)** | `journalctl --user -u eva-d -n 100 --no-pager` | `<EVA_HOME>/eva-d.log` |
| **macOS (`launchd`)** | `eva service logs -n 100` (reads `launchd` logs) | `<EVA_HOME>/eva-d.log` |
| **Windows (Task Scheduler `EvaDaemon`)** | `eva service logs -n 100` | `%EVA_HOME%\eva-d.log` |
| **Docker / Compose** | `docker compose logs -f eva` | container stdout/stderr |

For full subcommand flags, see [Commands](commands.md). For deterministic bundle verification, see [Release bundles](release-bundles.md).
