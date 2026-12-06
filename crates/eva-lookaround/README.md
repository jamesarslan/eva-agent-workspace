# eva-lookaround

Read-only survey of a code folder for Eva.

`eva-lookaround` inspects file names, bounded prefixes of non-secret text files, and read-only `git` metadata. It never runs scripts, builds, tests, or hooks from the folder, never follows symlinks, never modifies files, and never includes secret file contents in its output.

## Stable `--json` schema (`schema_version: 1`)

`eva look --json [FOLDER]` prints a single JSON object matching `LookReport`:

```json
{
  "schema_version": 1,
  "folder": "/path/to/folder",
  "languages": [
    {
      "name": "Rust",
      "files": 12,
      "lines": 1840,
      "evidence": ["Cargo.toml", "src/lib.rs"]
    }
  ],
  "build_tools": [
    {
      "name": "cargo",
      "test": { "command": "cargo test", "certainty": "usual", "evidence": ["Cargo.toml"] },
      "lint": { "command": "cargo clippy --all-targets", "certainty": "usual", "evidence": ["Cargo.toml"] },
      "build": { "command": "cargo build", "certainty": "usual", "evidence": ["Cargo.toml"] },
      "evidence": ["Cargo.toml"]
    }
  ],
  "ci_files": [
    {
      "path": ".github/workflows/ci.yml",
      "commands": ["cargo test"],
      "evidence": [".github/workflows/ci.yml"]
    }
  ],
  "agent_rules": [
    {
      "path": "AGENTS.md",
      "bytes": 2410,
      "lines": 58
    }
  ],
  "size": {
    "files": 42,
    "lines": 5120,
    "bytes": 182400,
    "largest_files": [
      { "path": "src/main.rs", "bytes": 24100, "lines": 620 }
    ]
  },
  "git": {
    "is_repo": true,
    "branch": "main",
    "clean": true,
    "commits": 14,
    "has_remote": true,
    "remote_hosts": ["example.com"],
    "evidence": [".git"]
  },
  "risks": [
    {
      "kind": "secret_file",
      "summary": "File name looks like a secret: .env",
      "evidence": [".env"]
    }
  ],
  "limits": {
    "hit": false,
    "reason": null,
    "files_seen": 42,
    "max_files": 5000,
    "max_duration_ms": 5000,
    "not_looked_at": []
  },
  "proposed_check": {
    "commands": ["gates/run.sh"],
    "reason": "The folder provides its own gate script at gates/run.sh.",
    "evidence": ["gates/run.sh"]
  }
}
```

### Field notes

- `certainty`: `"stated"` (command is declared in a project file such as `package.json` `scripts`, `Makefile`, or `justfile`) or `"usual"` (standard default command for the detected tool).
- `git.remote_hosts`: hostnames only; user names, tokens, and passwords in remote URLs are stripped and never emitted.
- `risks[].kind`: one of `"secret_file"`, `"secret_pattern"`, `"large_file"`, `"submodule"`, `"no_tests_found"`. Secret findings report file paths only and never include file contents.
- `limits.hit`: `true` when the file-count or time budget was reached; `limits.not_looked_at` lists paths or directories that were skipped.
- Error responses from `eva look --json` emit `{"error": "<one sentence>"}` with exit code `1`.
