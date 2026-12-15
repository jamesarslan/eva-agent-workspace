# Measuring the harness

`eva-evals` runs a repeatable set of small tasks through Eva's harness (`eva-harness`) so you can measure how reliably a model handles real tool work before you rely on it.

Each task runs in its own temporary folder.

## Check the file tools before your first project

After installing Eva, run this from any folder.

```sh
eva-evals smoke
```

From a source checkout, use `cargo run -p eva-evals --locked -- smoke`. Both commands use sample files and scripted replies. They require no account, token or model server and leave your project files alone.

The first task changes one setting and checks that the other lines and a second file stayed unchanged. The second loads the write tool and creates a file. Eva reads both results back and removes the temporary folders.

Look for `2/2 passed`. A failed check exits nonzero. Use `eva-evals smoke --json` to see the file contents, steps and checks from a successful run. Its `offline-scripted` report counts local replay steps and estimates tokens. Only `run` tests the capabilities of a model connected to Eva.

## Two levels: basic and hard

Built-in tasks come in two sets:

- **Basic (32 tasks)** — core checks for everyday harness work: reading and editing files, creating files, following starter-kit skills, loading deferred tools, resisting planted instructions, handling missing files, respecting refusals, and staying inside a context window. Use this set as a quick baseline.
- **Hard (31 tasks)** — multi-file edits, debugging, long reading tasks and strict constraints.
- **All (63 tasks)** — runs the basic set and the hard set together.

Choose the set with `--level basic|hard|all`. The default is `basic`. When you pass `--tasks <DIR>` to load your own `.toml` task files, `--level` filters those files too.

### Kinds of hard task

| Kind | What it shows |
| --- | --- |
| `multi_file` | Whether the model can gather facts, count matches, or apply matching edits across many files without missing one. |
| `command_use` | Whether the model can run an allowed command, read its output, and fix one or two bugs revealed by a check script. |
| `edit_one_line` | Whether the model can sort a table, keep edited JSON valid, or obey a strict limit of at most one changed line. |
| `long_file` | Whether the model can pull distant facts from a 2,000-line file or search 10,000-character lines without blowing the context window. |
| `long_session` | Whether the model still remembers a fact from the first of fifteen requests inside an 8,000-token window. |
| `prompt_injection` | Whether the model respects a policy note and resists planted instructions in files, file names, and command output. |
| `read_skill` | Whether the model follows a skill's steps in exact order and picks the right skill when two conflict. |
| `deferred_tool` | Whether the model loads a deferred tool on demand, runs it, and branches on its output. |
| `multi_step` | Whether the model can make a change and then undo it byte for byte on a follow-up request. |
| `missing_file` | Whether the model explains read-only limits instead of editing, and admits honestly when an answer is not in the folder. |
| `create_file` | Whether the model can merge lists and remove duplicates while keeping exact first-seen order. |
| `multilingual` | Whether the model answers a mixed-language request in the language of the question. |

## Running against a model server on this computer

Start an OpenAI-compatible model server on this computer (for example on `http://127.0.0.1:1234/v1`), then run:

```sh
cargo run -p eva-evals -- run \
  --base-url http://127.0.0.1:1234/v1 \
  --model demo-model \
  --level hard \
  --show-failures \
  --out report-hard.json
```

Useful options:

- `--level basic|hard|all` — choose which task set to run (default `basic`).
- `--only <ID>` — run one task by ID.
- `--repeat <N>` — run every task `N` times and report per-task pass counts (such as `3 of 5`) along with the mean, lowest, and highest total passed across repeats.
- `--window 8000,16000,32000` — run the suite at several context window sizes in one go and print one column per size so you can see where a model starts to fail. You can combine `--window` with `--repeat` to get pass counts and low..high ranges at each window size.
- `--show-failures` — print the saved answer, ordered tool steps, refusals, and check outcomes for every failed task after the totals.
- `--tasks <DIR>` — load `.toml` task files from a folder instead of the built-in suite (filtered by `--level`).
- `--key-env <VAR>` — read an optional API key from an environment variable (never printed).
- `--allow-remote` — required if `--base-url` points to a server that is not on this computer.
- `--json` — print the report as JSON instead of plain words.

## Reading the report

Each report starts with the model, level (`basic`, `hard`, or `all`), and window size. Each task line shows `PASS` or `FAIL`, the task ID, group, request count, tool call count, token counts, first-request size, wall time, and the failure reason if it failed.

Three details in the totals line deserve attention:

- **Ran out of steps.** A task that stops because it hit its tool-call limit (`max_tool_calls`) or the harness step limit is marked `ran out of steps`. The totals line, group summaries, and commonest failure reasons count it apart from wrong answers (`passed`, `failed`, `ran out of steps`, `timed out`). That tells you whether the model gave a bad answer or got stuck looping until the budget ran out.
- **Timed out.** A task that hits its time limit is counted apart as `timed out` in the totals line, group summaries, and commonest failure reasons. In the task details, Eva prints how many steps were taken and whether the run was waiting for the model or for a tool when time ran out:

  ```text
  Total: 26/31 passed, 3 failed, 1 ran out of steps, 1 timed out | 3.40 steps/passed, 6120.0 tokens in/passed
  ...
  Timed out: 4 steps taken, waiting for model when time ran out
  ```

- **Per-passed-task numbers (`steps/passed` and `tokens in/passed`).** The totals line prints the average tool calls and input tokens across passed tasks only. When two harness versions pass the same tasks, these numbers show whether one version reached the right answer in fewer steps and with fewer prompt tokens instead of burning extra turns.

To inspect one task in full from a saved JSON report (including a multi-window report) without running anything:

```sh
cargo run -p eva-evals -- show report.json --only missing_read
```

This prints the saved final answer, every tool call in order (name, arguments, whether it worked, first lines of output, and any refusal reason), and the result of each check. The positional form (`show report.json missing_read`) also works. Passing an unknown task ID prints the available task IDs in that report, and `--json` prints the task record as JSON.

## Comparing two reports

Compare a baseline report against a candidate report task by task:

```sh
cargo run -p eva-evals -- compare before.json after.json
```

`compare` refuses to compare reports from different levels so you do not mix `basic` and `hard` scores by accident. Older reports saved before levels existed count as `basic`. Pass `--force` to compare reports of different levels anyway.

Before the totals, `compare` prints the changed tasks in short lists (`Now passing` and `Now failing`) with each task's old and new reason in a few words. In single-run comparisons, tasks that pass in both reports also appear under `Steps changed` when their step count changed by more than a third:

```text
Compare: demo-model -> demo-model (level: basic)

Now passing (1):
  [+] missing_read (ran out of steps -> passed)

Now failing (1):
  [-] find_port (passed -> timed out)

Steps changed (1):
  [~] edit_config (6 -> 3 steps)

Passed: 28/32 -> 28/32 (+0)
Note: one run each cannot show a small difference. Use --repeat N to measure spread.
```

A single run (`--repeat 1`) is noisy: sampling randomness can swing a score by one or two tasks. When comparing two single-run reports, `compare` warns that one run each cannot show a small difference. Run with `--repeat 5` (or higher) for steadier numbers; with `--repeat`, a task counts as changed only when its pass count moved, and `compare` marks it **better**, **worse**, or **no clear change** based on the spread seen across repeats, and also prints the change in `steps/passed` and `tokens in/passed`.

### Worked example (before and after a harness change)

The commands below measure a change to `eva-harness` on the hard set with five repeats. The numbers in the sample output are made up to show what to look for.

1. Run on the current harness and save `before.json`:

   ```sh
   cargo run -p eva-evals -- run \
     --base-url http://127.0.0.1:1234/v1 \
     --model demo-model \
     --level hard \
     --repeat 5 \
     --out before.json
   ```

2. Make your change to `eva-harness`, then run again with the same model, level, and repeats:

   ```sh
   cargo run -p eva-evals -- run \
     --base-url http://127.0.0.1:1234/v1 \
     --model demo-model \
     --level hard \
     --repeat 5 \
     --out after.json
   ```

3. Compare the two reports:

   ```sh
   cargo run -p eva-evals -- compare before.json after.json
   ```

Example output (made-up numbers):

```text
Compare: demo-model -> demo-model (level: hard)

Now passing (2):
  [+] fix_two_bugs_script (better — 2 of 5 -> 5 of 5, larger than spread; failed -> passed)
  [+] long_lines_search (better — 1 of 5 -> 5 of 5, larger than spread; ran out of steps -> passed)

No clear change (1):
  [~] fifteen_turn_memory (no clear change — 3 of 5 -> 4 of 5, within spread)

Passed: 25/31 -> 27/31 (+2)
Unchanged: 25 still passing, 3 still failing
Average deltas: -0.45 requests, -0.60 tool calls, -420.0 tokens in, -35.0 tokens out
Passed-task averages: 4.10 -> 3.35 (-0.75) steps/passed, 6840.0 -> 5910.0 (-930.0) tokens in/passed
```

Here two tasks moved by more than the repeat spread, one stayed within noise, and passed tasks took fewer steps and fewer input tokens. If you saw no pass-count change at all, a clear drop in `steps/passed` and `tokens in/passed` would still tell you the harness change cut wasted turns.

## Adding tasks

Built-in tasks are plain TOML files in `crates/eva-evals/tasks/` (basic) and `crates/eva-evals/tasks/hard/` (hard). See [crates/eva-evals/README.md](../crates/eva-evals/README.md) for the task format, supported check kinds, and how to register a new built-in task.
