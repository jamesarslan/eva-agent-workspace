# Security Policy

## Supported Versions

Repairs go into the [latest release](https://github.com/jamesarslan/eva-agent-workspace/releases/latest). Say which version you use when you report.

## Reporting a Vulnerability

Please report security vulnerabilities privately, never in a public issue, pull request or discussion.

- **How:** use GitHub's private vulnerability reporting. On the repository, open the **Security** tab and choose **Report a vulnerability**, or go straight to <https://github.com/jamesarslan/eva-agent-workspace/security/advisories/new>. Only the maintainer sees the report.
- **What to include:** the affected version or commit, the operating system, steps to reproduce, what an attacker could do, and any fix you suggest. Never include real tokens, keys or private host names; use placeholders.
- **What happens next:** the maintainer aims to acknowledge a report within 72 hours and to give a first assessment or a timeline for a fix within 7 days. You will be credited in the advisory unless you ask not to be.

Please allow reasonable time for a fix and release before disclosing publicly.

Things that are known and documented, and therefore not vulnerabilities on their own: workers run as your user account without an operating-system sandbox, and the Turbo safety level lets a worker run any command your account can run (see [docs/safety.md](docs/safety.md)). A way around those documented limits, for example raising the safety level from a browser or phone, is a vulnerability.

## Deployment Security Guidance

Eva is built to be safe by default on a personal machine and to need explicit hardening before it is reachable from a network:

1. **Loopback by default:** `eva setup` binds `eva-d` to `127.0.0.1` only. Keep it on loopback unless you intentionally expose it behind an authenticated reverse proxy or private tunnel.
2. **API authentication** requires `Authorization: Bearer <token>` by default (`EVA_API_BEARER_TOKEN` in the environment or `secrets.env`). If no token is configured, protected routes refuse requests. Failed authentication attempts are rate-limited per client. An optional [Cloudflare Access browser sign-in](docs/hosting.md#sign-in-to-the-dashboard-with-cloudflare-access) accepts a signed identity for one owner on same-origin requests through a local tunnel. It cannot issue pairing codes.
3. **VPS / remote TLS guidance:**
   - Never expose plain HTTP `eva-d` directly to the public internet.
   - Terminate TLS in front of `eva-d` using a reverse proxy (Caddy, nginx, or Cloudflare Tunnel) bound to loopback (`127.0.0.1:4310`), or access it over a private overlay network (Tailscale / WireGuard).
   - When using Cloudflare Access, protect the whole site and set `cf_access_allowed_emails` in `eva.toml` to restrict the dashboard to expected addresses. The forwarded email alone cannot authenticate an API request.
   - Keep `EVA_HOME` and `secrets.env` owner-only (`0700` / `0600` on Unix).
4. **Vendor sign-ins and cryptography:** Eva runs vendor CLIs unmodified so their sign-in tokens stay with the vendor's tool. The one sign-in of Eva's own is OpenAI's "Sign in with ChatGPT" for open-source apps; its token is in a private file (`<EVA_HOME>/chatgpt/`, `0600`) and goes to OpenAI alone. SSH relies on OpenSSH and TLS relies on `rustls`.
