# Zero-Open-Ports Hosting with Cloudflare Tunnel & Access

Run `eva-d` bound strictly to loopback (`127.0.0.1:4310`) with no inbound firewall ports open on your VPS. Cloudflare Tunnel (`cloudflared`) maintains an outbound-only connection to Cloudflare's edge, and Cloudflare Access authenticates users before traffic reaches Eva.

## 1. Keep `eva-d` on loopback

In `$EVA_HOME/eva.toml` (default `/home/user/.eva-runtime/eva.toml`):

```toml
chat_engine = "harness"

[server]
bind = "127.0.0.1:4310"
cf_access_allowed_emails = ["owner@example.com"]
```

When `cf_access_allowed_emails` is non-empty, the dashboard requires a matching `Cf-Access-Authenticated-User-Email` header. The API still requires an Eva token by default. To use Access alone in a browser, follow the [personal dashboard sign-in guide](../../docs/hosting.md#sign-in-to-the-dashboard-with-cloudflare-access) after setting up the tunnel and Access policy.

Verify `eva-d` is healthy locally:

```bash
curl -fsS http://127.0.0.1:4310/api/health
```

## 2. Create a Cloudflare Tunnel

Install `cloudflared` on the host, authenticate, and create a named tunnel:

```bash
cloudflared tunnel login
cloudflared tunnel create eva-vps
cloudflared tunnel route dns eva-vps eva.example.com
```

Create `/etc/cloudflared/config.yml`:

```yaml
tunnel: <TUNNEL-UUID>
credentials-file: /etc/cloudflared/<TUNNEL-UUID>.json

ingress:
  - hostname: eva.example.com
    service: http://127.0.0.1:4310
    originRequest:
      noHappyEyeballs: true
  - service: http_status:404
```

Install and start the tunnel as a system service:

```bash
sudo cloudflared service install
sudo systemctl enable --now cloudflared
```

## 3. Protect the hostname with Cloudflare Access

1. Open **Zero Trust → Access → Applications → Add an application → Self-hosted**.
2. Set the application domain to `eva.example.com`.
3. Add an **Allow** policy matching the exact email addresses you listed in `cf_access_allowed_emails` (for example `owner@example.com`).
4. Require MFA or SSO through your identity provider.

## 4. Lock down the host firewall

With `cloudflared` running, you do not need ports `80`, `443`, or `4310` open to the internet:

```bash
sudo ufw default deny incoming
sudo ufw default allow outgoing
sudo ufw allow OpenSSH
sudo ufw enable
```

All browser and SSE traffic flows over HTTPS through Cloudflare Access to `127.0.0.1:4310`.
