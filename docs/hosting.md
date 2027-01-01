# Hosting Eva

Eva runs as a single Rust daemon (`eva-d`, default port `4310`) with a built-in web interface and health endpoint at `GET /api/health`. All state lives under `EVA_HOME` (default `/home/user/.eva-runtime`, or `/data` in containers).

## Native Installers & Packages

The [release page](https://github.com/jamesarslan/eva-agent-workspace/releases/latest) has installers, portable archives and three package files. Download the file you need and check it against `SHA256SUMS` from the same release. Each file points to the exact version and includes a checksum for each download. You can use these files directly, independently of any community listing.

- **Homebrew on macOS and Linux**. Put `eva.rb` in the `Formula` folder of your own tap. Use the full tap name to distinguish Eva from other programs named `eva`. This installs `eva`, `eva-d`, `wb` and `eva-evals`, plus `eva-ears` on macOS.
- **Scoop on Windows**. From the download folder, run `scoop install .\eva.json`. This installs the portable archive and adds an Eva shortcut.
- **WinGet on Windows**. If your computer allows local manifests, run `winget install --manifest .\winget-eva.yaml` for the per-user installer. Otherwise download the installer directly.

For people [building a release](release-bundles.md), the source files in `deploy/packaging/` are templates. Use the finished files from the release for installation.

- **Debian / Ubuntu (`.deb`) & Fedora / RHEL (`.rpm`)**: generate native packages from a Linux `xtask dist` tarball:
  ```bash
  cargo run -p xtask --locked -- linux-packages target/dist/eva-<version>-linux-x86_64.tar.gz
  ```

For a direct Linux user service without containers, install the hardened systemd unit in `deploy/vps/eva-d.service`:

```bash
mkdir -p ~/.config/systemd/user
cp deploy/vps/eva-d.service ~/.config/systemd/user/eva-d.service
systemctl --user daemon-reload
systemctl --user enable --now eva-d.service
sudo loginctl enable-linger "$USER"
```

## Docker & Docker Compose

Each release publishes a container image for `linux/amd64` and `linux/arm64` at `ghcr.io/jamesarslan/eva-agent-workspace`, tagged with the version (for example `0.31.0`), the minor version (`0.31`) and `latest`.

Run the published image on its own, with its data in a named volume and the port bound to loopback:

```bash
docker pull ghcr.io/jamesarslan/eva-agent-workspace:latest
docker run -d --name eva -p 127.0.0.1:4310:4310 -v eva-data:/data \
  ghcr.io/jamesarslan/eva-agent-workspace:latest
docker exec eva cat /data/secrets.env
```

Or use Docker Compose from a copy of the repository. `docker-compose.yml` names the published image, so `pull` fetches it and `up` starts it, with persistent storage in a named volume (`eva-data:/data`) and the port bound to loopback `127.0.0.1:4310`:

```bash
git clone https://github.com/jamesarslan/eva-agent-workspace.git
cd eva-agent-workspace
docker compose pull eva
docker compose up -d
```

To build the image from your copy of the source instead of pulling it:

```bash
docker compose up -d --build
```

On first boot, `deploy/docker/entrypoint.sh` creates:
- `/data/eva.toml` with `chat_engine = "harness"`, `bind = "0.0.0.0:4310"` (or the port in `EVA_PORT`, see below), and `telegram.enabled = false`.
- `/data/secrets.env` (mode `0600`) with a freshly generated `EVA_API_BEARER_TOKEN` if none was supplied via environment variable. The token is never printed to container logs; read it explicitly:
  ```bash
  docker compose exec eva cat /data/secrets.env
  ```

Verify health:

```bash
curl -fsS http://127.0.0.1:4310/api/health
```

### Another port (`EVA_PORT`)

Eva listens on port `4310` in the container. To use another port, set `EVA_PORT`:

```bash
EVA_PORT=4311 docker compose up -d
```

Or put `EVA_PORT=4311` in a file named `.env` next to `docker-compose.yml`. Without Compose, pass the variable and publish the same port:

```bash
docker run -d --name eva -e EVA_PORT=4311 -p 127.0.0.1:4311:4311 -v eva-data:/data \
  ghcr.io/jamesarslan/eva-agent-workspace:latest
```

What `EVA_PORT` does:

- At start, `deploy/docker/entrypoint.sh` writes the port to `/data/eva.toml` as `[server].bind = "0.0.0.0:<port>"`. A bind line that already ends in that port is kept as it is, so an address you set by hand, such as `127.0.0.1:4311`, stays.
- The container's health check asks the same port.
- In `docker-compose.yml` the published port (`127.0.0.1:<port>`) and the address Caddy forwards to (`tls` profile) follow it.
- It must be a number from 1 to 65535. Otherwise Eva is not started and the container says so in its log (`docker logs eva`).

With `EVA_PORT` not set, a new `eva.toml` gets `4310` and an existing `eva.toml` is never changed. So to go back to `4310` after using another port, start once with `EVA_PORT=4310`; removing the variable alone leaves the last port in `eva.toml`.

Only the container's start script and health check read `EVA_PORT`. `eva-d` and the other programs read the port from `eva.toml`. Eva does not read `PORT`. On Fly.io, Railway and Render leave `EVA_PORT` unset: their templates expect `4310`.

### Optional Compose Profiles

- **Automatic HTTPS (`tls`)**: starts Caddy with `deploy/vps/Caddyfile` and Let's Encrypt certificates:
  ```bash
  EVA_DOMAIN=eva.example.com docker compose --profile tls up -d
  ```
- **Local models (`local-llm`)**: starts Ollama on `127.0.0.1:11434`:
  ```bash
  docker compose --profile local-llm up -d
  ```
- **Web reading (`web-search`)**: starts a self-hosted Firecrawl-compatible reader service on port `3002` (set `[web].reader_url = "http://firecrawl:3002"` in `/data/eva.toml`):
  ```bash
  docker compose --profile web-search up -d
  ```

Profiles can be combined: `docker compose --profile tls --profile local-llm up -d`.

## Use the tools already installed on the server (server mode)

The ordinary container sees only its own files: none of the agent command-line tools, SSH keys or sign-ins on the server. Server mode starts the same image in another way, so Eva can use what is installed in your home folder there. From a copy of the repository on the server, as the user whose tools Eva should use (not root, not `sudo`):

```bash
deploy/docker/server-up.sh
```

`deploy/docker/server-up.sh --dry-run` says what it would do and changes nothing. The script starts `deploy/docker/compose.server.yml`, a Compose file of its own (project `eva-server`, container `eva-server`), and sets this:

- **Your user.** Eva runs with your user id and group id, so the files she writes belong to you.
- **Your home folder**, readable and writable, at the same path as on the server, with `HOME` pointing at it.
- **`/etc/passwd` and `/etc/group`**, read-only, so `ssh`, `git` and the agent tools find a name for your user id.
- **The server's own network** (`network_mode: host`). No port is published; Eva binds her port on the server itself: `4310`, or the one in `EVA_PORT`.
- **`PATH`** is `/usr/local/bin:/usr/bin:/bin:$HOME/.local/bin`: the image's own programs first, then the tools in `~/.local/bin`.
- **The data folder** `$HOME/eva-server-data` (name another with `EVA_DATA_DIR`), mounted at `/data`. The script creates it before the first start, readable by you only.
- **`label=disable`**, so the container may read your home folder where SELinux is enforcing.
- **The image**: the published one, or the one named in `EVA_IMAGE` (for example after `docker build -t eva-local .`).

The script waits until Eva answers, then prints her address and how to get a sign-in code:

```bash
docker exec -it eva-server eva connect
```

Stop her with `docker stop eva-server`. To start her again, or after pulling a newer image, run the script again.

If the port is already in use, for example by an Eva installed without Docker that holds `4310`, the script says so and starts nothing (it looks with `ss`, when that is installed). Choose another port:

```bash
EVA_PORT=4311 deploy/docker/server-up.sh
```

### What server mode gives up

Read this before you use it. In server mode the container is packaging, not a sandbox.

- **No network isolation.** Eva is on the server's own network and, unless you change it, listens on every network address of the server. Keep the sign-in token, close the port in your firewall to everyone who should not reach it, or set `[server].bind = "127.0.0.1:<port>"` by hand in `eva.toml` in the data folder and start again (a bind line that ends in the port in `EVA_PORT` is kept).
- **Your whole home folder.** Eva and every tool she starts can read and write everything in your home folder, including SSH keys and the sign-ins of the vendor tools.
- **The server's processes.** The container shares the server's process list (`pid: host`). Eva and the runs she starts share the run list in your home folder with the runs you start outside the container, and `wb` needs to see a run's process to know it is still going. Every process running as your user can be seen and stopped from inside the container.
- **No SELinux confinement.** `label=disable` switches off SELinux confinement for this container. The home folder is deliberately not relabelled with the `z` or `Z` mount option: that would rewrite the label of every file in it.
- **Only tools that run on Debian 12.** The image is Debian 12, and a tool from your home folder runs inside it. It must be under your home folder and work with Debian 12's system libraries (glibc 2.36). A program that needs newer system libraries does not start. Programs installed elsewhere on the server, such as in `/usr/bin` or `/opt`, are not visible. Only `~/.local/bin` is on the `PATH`.
- **Your user must be in `/etc/passwd`.** If your account comes from a directory service and has no line there, the tools find no name for it. Use the install without Docker instead.
- **Not with rootless Docker.** There the user ids inside a container are shifted, so Eva would not be your user. The script refuses to start.

The install without Docker (`deploy/vps/eva-d.service`, see [Native Installers & Packages](#native-installers--packages)) remains the plain way to run Eva on a server with its own tools. Server mode is for when you want her packaged as a container anyway.

## VPS Hosting (Hetzner, DigitalOcean, Linode, AWS EC2 & Lightsail)

A small 1–2 vCPU, 1–2 GB RAM Linux VPS (Debian 12 or Ubuntu 24.04) is sufficient for `eva-d` when using remote model providers.

1. **Provision & harden**: create a non-root user, disable SSH password login, and enable automatic security updates.
2. **Run Eva**: either via `docker compose up -d` or via the native binary + `deploy/vps/eva-d.service`. Keep `eva-d` bound to `127.0.0.1:4310` on the host.
3. **Expose over HTTPS**:
   - **Option A — Caddy (automatic Let's Encrypt)**: point an `A`/`AAAA` DNS record for `eva.example.com` at your VPS IP (for example `192.0.2.10`), allow TCP `80`/`443` in your firewall, and run Caddy with `deploy/vps/Caddyfile`. Note `flush_interval -1` is required so Server-Sent Events (`/chat/stream`) stream without buffering.
   - **Option B — Cloudflare Tunnel (zero open ports)**: follow `deploy/vps/cloudflare-tunnel.md` to expose `127.0.0.1:4310` through `cloudflared` and Cloudflare Access with no inbound ports open.
4. **Connect the iPhone app**: on the server run `eva phone --url https://eva.example.com` and scan the code drawn in the terminal. With Cloudflare Access in front, enter its service token in the app. See [Connect the iPhone app](phone.md).

## Cloud PaaS

### Fly.io

Template: `deploy/fly/fly.toml` (persistent volume at `/data`, `internal_port = 4310`, `/api/health` check).

```bash
fly apps create eva-app
fly volumes create eva_data --size 5 --region iad
fly secrets set EVA_API_BEARER_TOKEN="$(openssl rand -hex 32)"
fly deploy -c deploy/fly/fly.toml
```

### Railway

Template: `deploy/railway/railway.json` (Dockerfile builder with `/api/health` healthcheck).

1. Create a new Railway project from your repository.
2. Attach a persistent volume mounted at `/data`.
3. Set environment variables: `EVA_HOME=/data`, `PORT=4310`, and `EVA_API_BEARER_TOKEN`. `PORT` tells Railway which port Eva listens on; Eva herself does not read it.

### Render

Template: `deploy/render/render.yaml` (Docker web service blueprint with `/data` persistent disk and `/api/health` check).

1. In Render, choose **New → Blueprint** and point it at `deploy/render/render.yaml`.
2. Render generates `EVA_API_BEARER_TOKEN` automatically and mounts a 5 GB persistent disk at `/data`.

## Backups & Upgrades

### Backups

All Eva configuration, conversation history, and secrets live in `EVA_HOME` (`/data` in Docker, `/home/user/.eva-runtime` on bare metal).

- **Docker volume backup** (stop Eva briefly for a consistent snapshot):
  ```bash
  docker compose stop eva
  docker run --rm -v eva_eva-data:/data:ro -v "$PWD":/backup debian:bookworm-slim \
    tar -czf /backup/eva-data-backup.tar.gz -C /data .
  docker compose start eva
  ```
- **Bare-metal backup**:
  ```bash
  systemctl --user stop eva-d
  tar -czf eva-backup.tar.gz -C /home/user .eva-runtime
  systemctl --user start eva-d
  ```

Encrypt backups before shipping them off-host; `secrets.env` and the vault file contain credentials.

### Upgrades

- **Docker**:
  ```bash
  docker compose pull
  docker compose up -d
  curl -fsS http://127.0.0.1:4310/api/health
  ```
- **Native**: download the new release bundle, verify against `SHA256SUMS`, replace the binaries, and restart `eva-d.service`.

## Production Security Checklist

- [ ] **Never bind `eva-d` directly to a public interface** without TLS and authentication; bind to `127.0.0.1:4310` on VPS hosts and front with Caddy or Cloudflare Tunnel.
- [ ] **Require `EVA_API_BEARER_TOKEN`** (minimum 32 random bytes) and keep `secrets.env` mode `0600`. Never log or commit tokens.
- [ ] **Enforce Cloudflare Access** (`cf_access_allowed_emails` in `eva.toml`) when using Cloudflare Tunnel.
- [ ] **Keep container non-root**: the shipped `Dockerfile` runs as UID `10001` (`eva`) with no root privileges.
- [ ] **Restrict firewall ingress**: allow only `22` (SSH) and `80`/`443` (if using Caddy), or SSH-only when using Cloudflare Tunnel.
- [ ] **Verify SSE streaming**: confirm your reverse proxy disables response buffering (`flush_interval -1` in Caddy).
- [ ] **Monitor `/api/health`** and test restoring a backup of `EVA_HOME` before relying on it in production.

## Budget for a standalone container

The root Compose file limits the Eva service to 6 GiB of memory, one CPU and 512
processes or threads. Set `EVA_MEMORY_LIMIT`, `EVA_CPU_LIMIT` and `EVA_PIDS_LIMIT` before
starting Compose to adjust these defaults. Leave room for other services. A local model
or page reader in a separate container has its own budget. The separate server-mode
configuration mounts your home folder and has different privileges and limits.

On Linux with cgroup v2, the workbench uses the smaller of available host RAM and
remaining memory under visible cgroup limits. A low reading can delay or block a new
worker. This check does not reserve memory for jobs that start at the same time.

## Sign in to the dashboard with Cloudflare Access

By default, the dashboard asks for an Eva token. For a personal hub, you can let one owner use
Cloudflare Access instead. Put the entire HTTPS site behind Access with an exact email policy.
Run the tunnel on the same host, connect it to Eva over loopback and keep an Eva bearer token
configured. In the host's `eva.toml`, use the public hostname, first label of the Access team
domain, Application Audience (AUD) tag and owner's email.

```toml
[server.browser_access]
host = "hub.example.com"
team = "demo"
audience = "replace-with-the-application-audience"
email = "owner@example.com"
```

Restart Eva and open the dashboard in a browser with no saved Eva token. Eva checks the
[signed Access identity](https://developers.cloudflare.com/cloudflare-one/access-controls/applications/http-apps/authorization-cookie/validating-json/)
and same-origin browser request each time. This sign-in never sends the Eva token to the page.
Pairing another device still requires an Eva token. Hosted Chat and Native Work keep their own
checks and need matching grants below. Signing out can end [other Access sessions](https://developers.cloudflare.com/cloudflare-one/access-controls/access-settings/session-management/).
Remove the table and restart Eva to turn off this option.

## Create assistants in hosted Chat

Put the entire site behind Cloudflare Access with an exact owner email policy and keep Eva sign-in enabled.
Run the tunnel on the host with Eva listening on loopback. Add this separate table to the host's
`eva.toml`, using the application's AUD tag and the first label of the team domain. Restart Eva.

```toml
[server.chat_access]
host = "hub.example.com"
team = "demo"
audience = "replace-with-the-application-audience"
email = "owner@example.com"
```

Sign in on a phone or desktop browser. In Chat, use **+ → Create a chat assistant** or **Schedule a routine**.
Try “Create a bot that summarizes release notes” or “Review release notes every Friday at 9”.
If a local adviser is available, it can suggest an agent using the current request and up to six recent
messages from this chat. Review the instructions and model before saving. New assistants start
read-only, without connected apps. A chat assistant gets an empty conversation. Only a routine runs on a timer.

The owner can also view and edit each assistant’s [memory](memory.md#recap-a-chat-and-review-an-assistants-notes)
from Chat. This includes notes previously saved on the desktop.

In Eva Native Chat, ask for a skill in a text message. Review the checked results under the
answer and choose **Add** for that assistant or the chat’s visible project. **Take it back**
removes the assignment and leaves the documents in the library. A moved or archived chat,
a hidden project or a sandboxed folder cannot grant access through an old card. Other library
changes still require the computer running Eva.

Eva verifies the signed Access identity, application, browser origin and Eva sign-in again on save.
This setting does not enable Native Work approvals, permission changes or desktop settings.
Remove the table and restart Eva to turn off this hosted option.

## Owner access for Native Work

For a personal hub, keep Eva on loopback. Put the whole hostname behind Cloudflare Tunnel and an Access policy with your exact email. Keep Eva sign-in enabled. See the [tunnel guide](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.31.0/deploy/vps/cloudflare-tunnel.md).

If you already use Turbo and want to approve a session from that browser, add this table to the end of `eva.toml` on the host. Use the hostname without a scheme, the first label of your Access team domain and the Application Audience (AUD) tag from the Access application. Restart Eva after saving.

```toml
[server.work_access]
host = "hub.example.com"
team = "demo"
audience = "replace-with-the-application-audience"
email = "owner@example.com"
preselect = false
```

Open **Work → Start a Work session → Eva Native**, select a project and turn on **Project tools**. Choose **Allow everything for this session**. Review the two optional exceptions before starting. This can run commands, send messages and change or delete files as you. Keep a backup. Set `preselect = true` only if you want that box checked for new Native sessions. You still confirm at launch. Switch modes to stop automatic approvals.

To offer the choice in **Chat**, also configure **server.chat_access** for the same owner and set **hosted_chat_permissions = true** directly under **[server]**. This defaults to off. Restart Eva. The verified owner can then select **Extra checks → Allow everything** in a new or saved Native chat. No chat is preselected. This covers future steps in that chat until you turn it off, even after restart. Answer any existing approval cards separately. Dropping below Turbo suspends the allowance.

Eva checks the desktop browser origin, local tunnel connection, Eva sign-in and signed [Access application token](https://developers.cloudflare.com/cloudflare-one/access-controls/applications/http-apps/authorization-cookie/validating-json/). The issuer, audience, expiry and email must match. A forwarded email alone cannot turn it on. If a signing key just rotated, allow up to five minutes for a refresh. A phone, messaging app or another computer does not inherit this access. Pairing machines and changing the host safety level still require local setup.

With the same setup and Turbo active, the verified owner can open **Usage** and read or save **Your preferences** and **Facts and decisions** under **Agents → Memory**. **Save notes** changes only those two fields. Edit an agent’s tools, permissions and other settings on the computer running Eva.

Run `eva plugins enable-native` on the host to make eligible app connections available to Eva Native. Review the [app rules](plugins.md) separately. A tool you switched off stays off.
