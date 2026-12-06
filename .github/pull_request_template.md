## Summary

<!-- Briefly describe what this PR changes and why. -->

## Changes

-

## Verification

- [ ] `cargo build --workspace --locked` succeeds with zero warnings
- [ ] `cargo test --workspace --locked` passes
- [ ] `./gates/run.sh` ends with `GATES PASSED`
- [ ] No secrets, tokens, or private names introduced
- [ ] Tests use temporary directories (`EVA_HOME` / `USERPROFILE`) and never touch a real install
- [ ] User-visible changes are documented (and screenshots updated for interface changes)
- [ ] User-visible changes have a line under `## [Unreleased]` in `CHANGELOG.md`
- [ ] Abilities listed in `docs/parity.md` that this changes have their row updated
