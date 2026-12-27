# Working in this repository

This repository is made by a command from the [Eva workspace](https://github.com/jamesarslan/eva-agent-workspace). Do not change code here: the next version writes over it. Make the change in the workspace and follow its `AGENTS.md`.

- Build: `cargo build --locked`. Test: `cargo test --workspace --locked`, with `EVA_HOME` and `HOME` (on Windows `USERPROFILE`) set to a temporary folder.
- Never run `eva` for a trial without `EVA_HOME` set to a temporary folder. Without it you use the person's own chats and settings.
- `crates/eva-cli` is the program, `crates/eva-harness` the loop of the agent, `crates/eva-tui` the terminal, `crates/eva-turns` one turn with a model, `crates/eva-approvals` what is asked.
