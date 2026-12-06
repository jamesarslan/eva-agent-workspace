# Hosting Eva

Eva runs as a single Rust daemon (`eva-d`, default port `4310`) with a built-in web interface and health endpoint at `GET /api/health`. All state lives under `EVA_HOME` (default `/home/user/.eva-runtime`, or `/data` in containers).

## Native Installers & Packages

Release bundles for Linux, macOS, and Windows are built deterministically by `cargo run -p xtask -- dist` and published with `SHA256SUMS`.

- **Homebrew (macOS & Linux)**: template formula in `deploy/packaging/eva.rb` installs `eva`, `eva-d`, and `wb` with a managed background service.
- **Scoop (Windows)**: manifest template in `deploy/packaging/eva.json` exposes shims for `eva.exe`, `eva-d.exe`, and `wb.exe`.
- **Winget (Windows)**: singleton manifest template in `deploy/packaging/winget-eva.yaml`.
- **Debian / Ubuntu (`.deb`) & Fedora / RHEL (`.rpm`)**: generate native packages from a Linux `xtask dist` tarball:
  ```bash
  deploy/packaging/build-linux-packages.sh target/dist/eva-0.11.0-linux-x86_64.tar.gz target/packages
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

Each release publishes a container image for `linux/amd64` and `linux/arm64` at `ghcr.io/jamesarslan/eva-agent-workspace`, tagged with the version (for example `0.11.0`), the minor version (`0.11`) and `latest`.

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
- `/data/eva.toml` with `chat_engine = "harness"`, `bind = "0.0.0.0:4310"`, and `telegram.enabled = false`.
- `/data/secrets.env` (mode `0600`) with a freshly generated `EVA_API_BEARER_TOKEN` if none was supplied via environment variable. The token is never printed to container logs; read it explicitly:
  ```bash
  docker compose exec eva cat /data/secrets.env
  ```

Verify health:

```bash
curl -fsS http://127.0.0.1:4310/api/health
```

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
3. Set environment variables: `EVA_HOME=/data`, `PORT=4310`, and `EVA_API_BEARER_TOKEN`.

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
