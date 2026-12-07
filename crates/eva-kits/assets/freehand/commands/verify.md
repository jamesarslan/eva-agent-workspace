---
description: "Run project tests, build, and lint checks, inspect git diff, and report real command output honestly."
---

Follow the `eva-verify-and-ship` skill to verify the current workspace state without modifying behavior unless explicitly asked below.

1. Discover the real project commands from `AGENTS.md`, the manifest file, or CI config.
2. Run targeted tests, full tests, lint, and build/typecheck one at a time while preserving true exit codes (avoid piping directly to `tail`).
3. Review `git --no-pager status --short --branch`, `git --no-pager diff --stat`, `git --no-pager diff --check`, and the full diff for bugs, debug leftovers, secrets, or private identifiers.
4. Report every command run with its real pass/fail summary, any check that could not run with its reason, and any issues found in the diff.

Focus or extra instructions:
$ARGUMENTS
