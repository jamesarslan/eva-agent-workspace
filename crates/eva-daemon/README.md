# eva-d (crate `eva-runtime`)

The background service of Eva, built as the `eva-d` binary: the HTTP API and the owner-only
local socket, the built-in web interface, chat over the configured model lanes, approvals,
routines, notes and Workbench runs. By default it listens on `127.0.0.1:4310` and keeps its
data in `EVA_HOME` (`~/.eva-runtime` when that is not set).

- Set it up and start it with `eva setup` and `eva service`: see
  [Setup and service](../../docs/setup-and-service.md).
- Settings live in `<EVA_HOME>/eva.toml`. [`eva.example.toml`](eva.example.toml) shows the
  sections with comments; [Models and lanes](../../docs/models-and-lanes.md) explains
  `[[lanes]]`.
- The API: [Newer daemon API routes](../../docs/api-newer.md) and the
  [chat stream contract](../../docs/stream-contract.md).
- Hosting with Docker, systemd or a reverse proxy: [Hosting](../../docs/hosting.md).
- `tools/` holds test helpers (stand-in servers and fixtures). Tests never touch a real
  install; run them with `EVA_HOME` pointed at a temporary folder, as `gates/run.sh` does.
