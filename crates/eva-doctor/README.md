# eva-doctor

Environment checks for Eva. Each check is independent and returns one or more rows with
`{id, title, status, detail, fix}`. All machine access goes through the `HostEnv` trait so
tests inject fakes without touching the network or host tools.

## Checks ported

- `data-dir` (Data folder): writability, Unix permissions, macOS iCloud Drive location, and free disk space.
- `vault` (Credential vault): checks whether an OS credential store is available without opening it or reading secrets.
- `gpu` (GPU): Apple Silicon (Metal), NVIDIA (`nvidia-smi` / WSL), Vulkan (`vulkaninfo --summary`), or CPU fallback.
- `clis` (`cli-*`, `agents`, `git`): installed agent CLIs, PATH visibility, summary row, and Git (including the macOS `/usr/bin/git` shim guard).
- `ports` (`port-model`, `port-firecrawl`): model server port (default `10532`, verified against `<EVA_HOME>/run/serve.json`) and page-crawling port (`3002`).
- `local-model` (`local-model` / `local-model-<id>`): local model lanes configured in `<EVA_HOME>/eva.toml` pointing at loopback addresses.
- `docker` (Docker): CLI presence, WSL fallback on Windows, daemon reachability, and Compose v2.
- `ssh` (SSH client): `ssh`, `ssh-keygen`, and `ssh -V`.
- `ssh_kex` (SSH key exchange, new): checks `ssh -Q kex` and `ssh -V` (never connects) for post-quantum hybrid key exchange (`mlkem768x25519-sha256` or `sntrup761x25519-sha512`).
- `proxy` (Proxy and loopback): checks whether `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` exclude `127.0.0.1` and `localhost` via `NO_PROXY`.

## Python-only checks dropped on purpose

- `python`: Eva ships as Rust binaries, so no Python runtime gate is needed.
- `packages`: no Python package dependencies to verify.
- `pip`: install-command helper only existed for missing Python packages.

## Checks still to port

- `engine`: managed local `llama-server` binary check.
- `terminal`: Linux terminal emulator check.
- `sandbox`: Linux Electron user-namespace / setuid / AppArmor sandbox check.
- `automation`: macOS Terminal Apple Events permission check.

## Checks handled elsewhere

- `quarantine`: macOS `com.apple.quarantine` extended attribute is cleared by the installer, so no doctor check is needed.
