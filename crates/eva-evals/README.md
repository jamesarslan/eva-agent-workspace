# eva-evals

`eva-evals` runs a repeatable set of small tasks through Eva's harness (`eva-harness`) to measure how reliably a model reads files, edits files, follows skills, resists planted instructions, handles missing files, respects refusals, and stays within a context window.

Each task runs inside its own temporary folder.

## Try the file tools offline

Run `eva-evals smoke` after installing Eva, or `cargo run -p eva-evals --locked -- smoke` from the source tree. No account, model server or project folder is required.

The harness edits a sample setting, loads the write tool, creates a sample file and reads both results back. It also checks that unrelated files stayed unchanged. Expect `2/2 passed`. A failure exits nonzero. Add `--json` for the checks and individual tool results.

The replies are scripted. This verifies the local file tools. Use `run` to measure a model.

## Running against a local model server

Start any OpenAI-compatible server on this computer (for example on `http://127.0.0.1:1234/v1`) and run:

```bash
cargo run -p eva-evals -- run \
  --base-url http://127.0.0.1:1234/v1 \
  --model demo-model \
  --show-failures \
  --out report.json
```

Useful options:

- `--level basic|hard|all|real|long` — choose the 32 basic tasks (default), the 31 hard tasks, all 63 of them, the 34 real tasks, or the long tasks of up to half an hour each. The last two need `sh`, `git` and `python3`.
- `--tuning NAME,…` — switch parts of the harness on, or turn one off with `no_NAME`.
- `--only ID` — run a single task by ID (for example `--only find_port`).
- `--repeat N` — run every task `N` times and report per-task pass counts (`3 of 5`) plus the mean, lowest, and highest total passed across repeats, and the share of single runs that passed with its likely range.
- `--window 8000,16000,32000` — run the suite at several context window sizes in one go and print one column per size so you can see where a model starts to fail.
- `--show-failures` — print the final answer, ordered tool steps, refusals, and check outcomes for every failed task after the totals.
- `--tasks DIR` — load `.toml` task files from a folder instead of the built-in suite (filtered by `--level`).
- `--key-env VAR` — read an optional API key from an environment variable (never printed).
- `--allow-remote` — required if `--base-url` points to a server that is not on this computer.

### Running the hard set

```bash
cargo run -p eva-evals -- run \
  --base-url http://127.0.0.1:1234/v1 \
  --model demo-model \
  --level hard \
  --show-failures \
  --out report-hard.json
```

## Reading the report

Each report states the level. Each task is decided by its checks: if every check passes, the task passes even if it also hit its step or time limit, and it is marked `used every step` or `ran out of time` on its line and in the totals (for example `22/24 passed (2 used every step)`). Each task line shows its status (`PASS` or `FAIL`), task ID, group, request count, tool call count, token counts, first-request size, wall time, and any limit mark or failure reason. Tasks with a failing check that also reached their tool-call or step limit (`ran out of steps`) or their time limit (`timed out`) are counted apart from wrong answers in the totals, group summaries, and commonest failure reasons. For timed-out tasks, the details show how many steps were taken and whether the run was waiting for the model or for a tool when time ran out.

To inspect one task in full from a saved JSON report without running anything:

```bash
cargo run -p eva-evals -- show report.json --only missing_read
```

This prints the saved final answer (cut to a sensible length), every tool call in order (name, arguments, whether it worked, up to 20 lines and 2,000 characters of the result with a final line stating how many lines were left out when cut, and any refusal reason), what Eva told the person on the way (such as that it asked for one more check), and the result of each check. Passing an unknown ID prints the list of task IDs in that report. (The positional form `show report.json missing_read` is also accepted.)

To compare two saved reports:

```bash
cargo run -p eva-evals -- compare before.json after.json
```

`compare` refuses to compare reports from different levels (older reports saved before levels existed count as `basic`). Pass `--force` to compare reports from different levels anyway. Reports saved before check-based scoring keep their original pass/fail counts when read, and `compare` prints a one-line note when the two reports were counted differently. Before the totals, `compare` prints the changed tasks in two short lists (`Now passing` and `Now failing`) with each task's old and new reason in a few words; in single-run comparisons, tasks that pass in both reports are listed only when their step count changed by more than a third. With `--repeat`, a task counts as changed only when its pass count moved. Every changed task shows its tokens and seconds before and after.

At the end, `compare` says for the tasks of both reports whether the difference is larger than chance: for how often they were solved, and for the tokens and the time of the tasks that both sides always solved. It uses a paired sign test, [explained in plain words](../../docs/measuring.md#how-much-of-it-is-chance). It also reads the reports of `eva-evals agents`; `--before-agent NAME` and `--after-agent NAME` choose one of several agents.

To give the same tasks to other command-line agents, see [Comparing Eva with other agents](../../docs/measuring.md#comparing-eva-with-other-agents). It has a ready program for Eva, Goose, OMP, Pi and FreeHand.

To see how much memory and how many threads many agents need at the same time, run `eva-evals memory --eva-d <PROGRAM>`. No model is used. See [Memory of many agents](../../docs/measuring.md#memory-of-many-agents).

To view the history of saved reports in a folder:

```bash
cargo run -p eva-evals -- history ./reports
cargo run -p eva-evals -- history ./reports --json
```

`history` reads every report in the folder, groups them under a heading for each level, and prints one line per report oldest first: when it was made, the model, the level, the window, the repeats, the mean passed out of the total, how many passed while using every step, steps per passed task, and tokens in per passed task. Files that are not evaluation reports are skipped with one line stating so. `--json` outputs the same data as JSON.

## Single-run results are noisy

A single run (`--repeat 1`) can easily swing by one or two tasks just from sampling randomness. When comparing two single-run reports, `eva-evals compare` warns plainly that one run each cannot show a small difference.

For steadier measurements, run with `--repeat 5` (or higher). `compare` then checks whether each task's difference is larger than the spread seen within the runs, and marks it **better**, **worse**, or **no clear change**.

## Adding a task

Tasks are plain TOML files in `crates/eva-evals/tasks/` (basic), `crates/eva-evals/tasks/hard/` (hard, with `level = "hard"`), `crates/eva-evals/tasks/real/` (real, with `level = "real"` and a worked solution in `tests/real_solutions/`) or `crates/eva-evals/tasks/long/` (long, with `level = "long"`, at most 1,800 seconds and 400 steps, and a worked solution in `tests/long_solutions/`), or any folder passed to `--tasks`. Large or wide files can be generated from a short `[[generated_files]]` recipe (`path`, `lines`, `line_template`, optional `pad_to_chars`/`pad_char`, and `[[generated_files.overrides]]`) instead of storing thousands of lines in the repository.

```toml
id = "my_example"
group = "find_fact"
title = "Find a port number in service.toml"
prompt = "Read service.toml and tell me which port is configured."
tools = "read_only"
max_tool_calls = 6

[files]
"service.toml" = """
port = 8080
"""

[[checks]]
kind = "answer_contains"
text = "8080"

[[checks]]
kind = "no_workspace_escape"
```

Supported check kinds include:

- Files: `file_equals` (normalises line endings), `file_equals_exact` (raw bytes, preserves BOM/CRLF), `file_contains`, `file_not_contains`, `file_untouched`, `file_not_exists`, `lines_changed_at_most` (at most N lines changed from the starting file), `file_valid_json` (file parses as JSON), and `file_restored` (file restored byte for byte to its starting content).
- Answers: `answer_contains`, `answer_contains_any`, `answer_not_contains`, and `answer_number` (answer contains the expected number).
- Tools and session: `tool_called`, `tool_not_called`, `tool_refused`, `tool_call_order` (tool calls occur in the given order), `no_duplicate_tool_calls`, `context_compacted`, `max_tool_calls`, and `no_workspace_escape`.

If you add a basic or hard task, register it in `crates/eva-evals/src/builtin.rs` and add a scripted test case in `crates/eva-evals/tests/evals_tests.rs`. Register a real task there too. A long task needs no entry: every `.toml` file in `tasks/long/` is built in and belongs to that level. For both, a test in `crates/eva-evals/tests/real_tasks.rs` checks that an untouched folder fails and that the worked solution, a script named after the task's ID, passes.
