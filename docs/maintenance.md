# Operations, upgrades, and maintenance

This guide covers day-2 operations for Eva (`eva`, `eva-d`, `wb`, and `eva-evals`): checking for updates safely, upgrading and rolling back across every install method, backing up and migrating `EVA_HOME`, rotating `EVA_API_BEARER_TOKEN`, and diagnosing service issues.

For initial installation and hosting topologies, see [Hosting](hosting.md), [Setup and service](setup-and-service.md), and [Privacy and security](privacy-and-security.md).

## Checking for updates safely

Run `eva update` to inspect your installed version, platform, and install mode (`bundle`, `source`, or `cargo`) without touching the network:

```bash
eva update
```

To check the GitHub Releases API for a newer version over HTTPS:

```bash
eva update --check
eva update --check --json
```

You can override the release metadata endpoint (for example, an internal mirror) with `--source <https-url>`.

**Why Eva never auto-updates or auto-executes downloads:**

- `eva update --check` only fetches release metadata over strict `https://` with a 5-second timeout; non-`https://` URLs are rejected.
- Eva never downloads a binary in the background, never pipes remote scripts into a shell, and never replaces executables automatically.
- Every release archive ships with a `SHA256SUMS` file so you can verify checksums locally before replacing binaries.

## Upgrading and instant rollback

After upgrading or rolling back binaries, restart the daemon so the running `eva-d` matches the `eva` CLI. `eva service status` warns you if the running daemon reports a different version than the CLI.

> **Upgrading from 0.11 to 0.12 or later:** Eva now starts runs only in allowed folders: your main project, the scratch folder, the folders of switched-on projects, and folders listed under `[workbench] run_folders`. If you start runs anywhere else, list those folders first. See [Upgrading from 0.11](server.md#upgrading-from-011).

### Native bundles (`install.sh` / `install.ps1`)

Release bundles install `eva`, `eva-d`, `wb`, and `eva-evals` into `~/.local/bin` on Linux/macOS or `%LOCALAPPDATA%\Programs\Eva` on Windows. Both `install.sh` and `install.ps1` verify `SHA256SUMS` before copying files and save every replaced binary next to the new one with a `.previous` suffix.

**Upgrade on Linux / macOS:**

```bash
sha256sum -c SHA256SUMS --ignore-missing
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
for bin in eva eva-d wb eva-evals; do
  mv -f "$HOME/.local/bin/${bin}.previous" "$HOME/.local/bin/${bin}"
done
eva service start
eva service status
```

**Upgrade on Windows (PowerShell):**

```powershell
Get-FileHash -Algorithm SHA256 .\eva-<version>-windows-x86_64.zip
Expand-Archive .\eva-<version>-windows-x86_64.zip -DestinationPath .\eva-release
.\eva-release\install.ps1 -DryRun
.\eva-release\install.ps1
eva service restart
eva service status
```

**Instant rollback on Windows (PowerShell):**

```powershell
eva service stop
$binDir = Join-Path $env:LOCALAPPDATA 'Programs\Eva'
foreach ($bin in @('eva.exe', 'eva-d.exe', 'wb.exe', 'eva-evals.exe')) {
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

Copy the rebuilt binaries from `target/release/` (`eva`, `eva-d`, `wb`, `eva-evals`) into your bin folder (or keep `*.previous` copies first), then run `eva service restart`. To roll back, check out the previous tag, rebuild with `--locked`, and restart.

### Docker Compose

**Upgrade:**

```bash
docker compose pull
docker compose up -d
curl -fsS http://127.0.0.1:4310/api/health
```

**Rollback:**

Pin the `image:` field in `docker-compose.yml` to the previous release tag or immutable digest (for example `ghcr.io/jamesarslan/eva-agent-workspace:0.11.0` or `ghcr.io/jamesarslan/eva-agent-workspace@sha256:...`), then run:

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
| `integrations.json` | Saved plugin account metadata (non-secret fields; secrets stay in the OS vault). |
| `secrets.env` | Optional `EVA_API_BEARER_TOKEN` file (must remain mode `0600`). |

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
   Checks `EVA_HOME` permissions (`0700`), local tools, ports, and configuration sanity.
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
