# Contributing

This repository is made by a command from the [Eva workspace](https://github.com/jamesarslan/eva-agent-workspace). The code there is the only source, so please send changes there. `MADE-FROM.txt` names the commit that this copy comes from.

1. Fork the workspace. The agent is `crates/eva-cli` without its feature `full`, and the crates it needs have the same names there.
2. Try the agent alone: `cargo test -p eva-cli --no-default-features --locked`.
3. Open a pull request against `main` of the workspace. Its `CONTRIBUTING.md` and `AGENTS.md` have the rules.

A pull request here is welcome as a report. The maintainer carries the change over, with your name as the author, and it comes back with the next version.

For a bug, an issue here is right. Leave out keys, private addresses and the names of private projects.
