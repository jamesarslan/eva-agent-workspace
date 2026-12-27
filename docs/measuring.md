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

## The task sets

Built-in tasks come in four sets:

- **Basic (32 tasks)** — core checks for everyday harness work: reading and editing files, creating files, following starter-kit skills, loading deferred tools, resisting planted instructions, handling missing files, respecting refusals, and staying inside a context window. Use this set as a quick baseline.
- **Hard (31 tasks)** — multi-file edits, debugging, long reading tasks and strict constraints.
- **All (63 tasks)** — runs the basic set and the hard set together.
- **Real (34 tasks)** — longer jobs in small made-up projects, checked by running the result. See [Real tasks](#real-tasks).
- **Long** — the same kind of work, but more of it. See [Long tasks](#long-tasks).

Choose the set with `--level basic|hard|all|real|long`. The default is `basic`. When you pass `--tasks <DIR>` to load your own `.toml` task files, `--level` filters those files too.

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

### Real tasks

The real set needs `sh`, `git` and `python3`. A task gives the model a small project and a request in the words of a person, for example "the totals are a cent off on some credit notes". When the model is done, a check script that the model never saw runs the program, reads the files or looks at the Git history.

| Group | Tasks | What it shows |
| --- | --- | --- |
| `fix_bug` | 6 | Finding the cause of a fault and repairing it without breaking the rest. |
| `data_work` | 5 | Joining, converting and adding up untidy data without hiding what is missing. |
| `add_feature` | 4 | Adding something that follows how the program already works. |
| `large_folder` | 4 | Finding the right places among many files. |
| `refactor` | 3 | Changing the structure and keeping the behaviour. |
| `git_work` | 3 | Splitting, undoing and finding commits. |
| `follow_rules` | 3 | Keeping the project's own rules and a "do not change anything". |
| `long_job` | 3 | Finishing every one of many steps. |
| `recovery` | 3 | Going on after a step fails half way. |

Two tests keep the set honest: every task fails in an untouched folder and passes with a worked solution. The solutions are in `crates/eva-evals/tests/real_solutions/`.

### Long tasks

A long task may take up to 1,800 seconds and 400 steps. It shows whether a model still finishes the job when it takes many steps. The groups, the hidden check scripts and the needed programs are those of the real tasks, and the same two tests keep the set honest. The solutions are in `crates/eva-evals/tests/long_solutions/`.

Plan the time: one task with three repeats can run for an hour and a half. `--only <ID>` runs one of them, and `all` does not include them.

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

- `--level basic|hard|all|real|long` — choose which task set to run (default `basic`).
- `--only <ID>` — run one task by ID, or several with commas between them.
- `--repeat <N>` — run every task `N` times and report per-task pass counts (such as `3 of 5`) along with the mean, lowest, and highest total passed across repeats, and the share of all single runs that passed with its [likely range](#how-much-of-it-is-chance).
- `--window 8000,16000,32000` — run the suite at several context window sizes in one go and print one column per size so you can see where a model starts to fail. You can combine `--window` with `--repeat` to get pass counts and low..high ranges at each window size.
- `--show-failures` — print the saved answer, ordered tool steps, refusals, and check outcomes for every failed task after the totals.
- `--tasks <DIR>` — load `.toml` task files from a folder instead of the built-in suite (filtered by `--level`).
- `--key-env <VAR>` — read an optional API key from an environment variable (never printed).
- `--allow-remote` — required if `--base-url` points to a server that is not on this computer.
- `--vertex-project <PROJECT>` — use a Gemini model on Google Vertex through the Google sign-in on this computer, in place of `--base-url`. The project name is not written to the report. Google may charge for it.
- `--thinking low|medium|high|xhigh|max|default` — how long the model thinks. Without it, a model on your own server gets [the level Eva would ask for](models-and-lanes.md#your-own-model-server), and `default` keeps the model’s own. The report names the level.
- `--jobs <N>` — how many tasks run at the same time. Leave it at 1 for a model on this computer.
- `--tuning <NAMES>` — switch parts of the harness on, or turn one off with `no_` before its name. See [Trying an idea](#trying-an-idea).
- `--json` — print the report as JSON instead of plain words.

A task that ends because the model server failed is run again, up to two times, and is reported apart from a wrong answer.

## Reading the report

Each report starts with the model, level, and window size. Each task line shows `PASS` or `FAIL`, the task ID, group, request count, tool call count, token counts, first-request size, wall time, and the failure reason if it failed.

Four details in the totals deserve attention:

- **Ran out of steps.** A task that stops because it hit its tool-call limit (`max_tool_calls`) or the harness step limit is marked `ran out of steps`. The totals line, group summaries, and commonest failure reasons count it apart from wrong answers (`passed`, `failed`, `ran out of steps`, `timed out`). That tells you whether the model gave a bad answer or got stuck looping until the budget ran out.
- **Timed out.** A task that hits its time limit is counted apart as `timed out` in the totals line, group summaries, and commonest failure reasons. In the task details, Eva prints how many steps were taken and whether the run was waiting for the model or for a tool when time ran out:

  ```text
  Total: 26/31 passed, 3 failed, 1 ran out of steps, 1 timed out | 3.40 steps/passed, 6120.0 tokens in/passed
  ...
  Timed out: 4 steps taken, waiting for model when time ran out
  ```

- **Per-passed-task numbers (`steps/passed` and `tokens in/passed`).** The totals line prints the average tool calls and input tokens across passed tasks only. When two harness versions pass the same tasks, these numbers show whether one version reached the right answer in fewer steps and with fewer prompt tokens instead of burning extra turns.

- **Tokens per solved task.** All tokens in and out, those of failed tries too, divided by the number of solved runs. A model that fails cheaply does not look cheap here.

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

Before the totals, `compare` prints the changed tasks in short lists (`Now passing` and `Now failing`) with each task's old and new reason in a few words, and the tokens and seconds of one run before and after. In single-run comparisons, tasks that pass in both reports also appear under `Steps changed` when their step count changed by more than a third:

```text
Compare: demo-model -> demo-model (level: basic)

Now passing (1):
  [+] missing_read (ran out of steps -> passed) 9120 -> 4310 tokens, 41.0 -> 18.2 s

Now failing (1):
  [-] find_port (passed -> timed out) 2875 -> 12040 tokens, 9.4 -> 120.0 s

Steps changed (1):
  [~] edit_config (6 -> 3 steps) 6410 -> 3350 tokens, 22.8 -> 12.1 s

Passed: 28/32 -> 28/32 (+0)
Note: one run each cannot show a small difference. Use --repeat N to measure spread.
```

A single run (`--repeat 1`) is noisy: sampling randomness can swing a score by one or two tasks. When comparing two single-run reports, `compare` warns that one run each cannot show a small difference. Run with `--repeat 5` (or higher) for steadier numbers; with `--repeat`, a task counts as changed only when its pass count moved, and `compare` marks it **better**, **worse**, or **no clear change** based on the spread seen across repeats, and also prints the change in `steps/passed` and `tokens in/passed`.

`compare` also reads the reports of [`eva-evals agents`](#comparing-eva-with-other-agents). When a report holds several agents, choose one with `--before-agent <NAME>` and `--after-agent <NAME>`. Both options may name an agent of the same file:

```sh
eva-evals compare agents.json agents.json --before-agent eva --after-agent goose
```

### How much of it is chance

A model does not do the same thing twice, so two reports of the same version differ too. `eva-evals` shows this in two ways.

**The likely range** stands beside a share of passed runs, for example `50.0%` and `25-75%` for 6 of 12. After very many runs of the same tasks the share would very likely be in that range (statisticians call it a 95% Wilson interval). More repeats make it narrower. It says nothing about tasks that are not in the set.

**The end of `compare`** says whether a difference is larger than chance. It looks at every task that both reports hold and asks only one thing: did it get better, worse, or stay the same? With no real difference, every task that changed is a coin toss: better and worse are equally likely. Eight tasks better and one worse is then as rare as eight heads in nine tosses. `compare` says how often a split at least that uneven comes up by luck, and calls it larger than chance below 5 of 100. (This is a paired sign test.) It does this three times: for how often tasks were solved, and for the tokens and the time of the tasks that both sides solved in every run.

Three things to keep in mind:

- With fewer than six changed tasks the answer is always that it cannot be told from chance.
- A task counts once, whether it changed a little or a lot. Look at the tokens and seconds above to see how much.
- "Can be chance" does not mean that both are equally good. It means that these runs do not show it. Run more tasks or repeats.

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
  [+] fix_two_bugs_script (better — 2 of 5 -> 5 of 5, larger than spread; the answer is wrong -> passed) 10974 -> 9437 tokens, 31.4 -> 27.0 s
  [+] long_lines_search (better — 1 of 5 -> 5 of 5, larger than spread; ran out of steps -> passed) 7722 -> 6641 tokens, 22.1 -> 19.0 s

No clear change (1):
  [~] fifteen_turn_memory (no clear change — 3 of 5 -> 4 of 5, within spread) 6561 -> 6889 tokens, 18.7 -> 19.7 s

Passed: 25/31 -> 27/31 (+2)
Unchanged: 25 still passing, 4 still failing
Average deltas: -0.48 requests, -0.48 tool calls, -801.6 tokens in, -40.0 tokens out
Passed-task averages: 4.36 -> 3.89 (-0.47) steps/passed, 6770.3 -> 6062.9 (-707.4) tokens in/passed

In the 31 tasks of both reports:
  Tokens per solved task: 8260 -> 6846 (in and out, with those of failed tries)
  Seconds per task: 19.9 -> 17.5

Larger than chance? Each changed task counts once, whether it changed a little or a lot.
  Solved: 3 more often, 0 less often, 28 the same. Only 3 changed. With fewer than 6 this cannot be told from chance, whichever way they went.
  Tokens, in tasks both always solved: 23 with fewer, 2 with more, 0 the same. With no real difference, a split at least this uneven comes up in fewer than 1 of 100 comparisons. The difference is larger than chance.
  Time, in tasks both always solved: 23 faster, 2 slower, 0 the same. With no real difference, a split at least this uneven comes up in fewer than 1 of 100 comparisons. The difference is larger than chance.
```

Here two tasks moved by more than the repeat spread and one stayed within noise. That is too few to say that the new version solves more. But 23 of 25 tasks needed fewer tokens and less time, which luck hardly ever does: this change cut wasted turns.

## Trying an idea

Some parts of the harness can be switched, so that one build can be measured with and without them. A report starts from what `eva run` has on. All of them are on there, and `no_` before a name turns one off:

```sh
eva-evals run --base-url http://127.0.0.1:1234/v1 --model demo-model --level real \
  --repeat 3 --tuning no_shell_line --out without-shell-line.json
```

Change one thing at a time and keep the model, level, window and repeats the same. Measure the same build twice first: the difference between those two runs is the noise. `compare` tells you [whether a difference is larger than chance](#how-much-of-it-is-chance). An idea is worth keeping when it passes more tasks than the noise explains, or passes as many with fewer tokens, on a hosted model and on a small local one.

## Comparing Eva with other agents

`eva-evals agents` gives the same tasks to any command-line agent and checks the results in the same way:

```sh
eva-evals agents --agent eva=./run-eva.sh --agent other=./run-other.sh \
  --level real --repeat 3 --jobs 2 --out agents.json
```

Each agent is a program you write. Eva starts it in the task's folder with the request as its only argument, and it prints the answer. Give every agent the same model, effort and limits, or the numbers compare the models. These variables are set for it:

- `EVAL_TURN` — 1 for the first request of a task, 2 for the next one.
- `EVAL_SESSION_DIR` — a private folder that stays the same for all requests of one task.
- `EVAL_USAGE_FILE` — a file where the program can write [what it used](#what-an-agent-used).

Eva stops an agent at the time limit of the task. It cannot count the steps of another program, so set that limit in your program: 400 for the long tasks.

Tasks that look at Eva's own steps are left out, because other agents do not report them.

The report has one line for each agent and one for each task:

```text
Agent                     Passed   Share  Likely range  Tokens in     Cached       Out   Per solved  Seconds
eva                         9/12   75.0%        47-91%      81240      70112      2310       111400       64
other                       6/12   50.0%        25-75%    unknown    unknown   unknown      unknown       71

Task              eva     other
count_the_stock  3 of 3    1 of 3
```

`Tokens in`, `Cached`, `Out` and `Seconds` are the mean for one task, and `Tokens in` includes the cached ones. `Per solved` is what one solved task cost in tokens in and out, with the tokens of failed tries. To see whether two agents really differ, give the saved report to [`compare`](#comparing-two-reports).

### What an agent used

The usage file holds one JSON object. All fields can be left out:

```json
{"requests": 4, "tokens_in": 6260, "tokens_cached": 5528, "tokens_out": 301, "tool_calls": 2}
```

- `tokens_in` includes the cached tokens. `requests` are the calls to the model.
- Write `null` or `"unknown"` for a number that the agent does not tell, or leave the field out. The report then says `unknown`, not 0. `requests` or `tokens_in` of 0 also count as unknown, because no agent works without them.
- The numbers are those of this request, and the requests of a task are added up. Many agents only know the total of the whole session. Add `"session_total": true` then, or a task with two requests counts the first one twice.
- When the numbers of only some runs are known, `Per solved` says `over` before the number, and a line below the table names how many are missing. A program that is stopped at the time limit usually has no time to write its file.

### Programs for five agents

These start Eva, Goose, OMP, Pi and FreeHand with the same model on an OpenAI-compatible server. They need `jq`. Put them in one folder, make them executable with `chmod +x run-*.sh`, and name the server, the model and its context window first:

```sh
export SERVER=http://127.0.0.1:1234 MODEL=demo-model WINDOW=32768
HOME="$(mktemp -d)" eva-evals agents --level real --repeat 3 --out agents.json --agent eva=./run-eva.sh \
  --agent goose=./run-goose.sh --agent omp=./run-omp.sh --agent pi=./run-pi.sh --agent freehand=./run-freehand.sh
```

Each program keeps its settings and its conversation in `EVAL_SESSION_DIR`. The empty home folder keeps your own instructions, skills and sign-ins out of the comparison. **All five let the model change files and run commands without asking.** Run them in a container, a virtual machine or another sandbox. They were checked with Goose 1.64, OMP 19.8, Pi 1.11 and FreeHand 0.1.6. Other versions may have other options.

The programs do not choose how long the model thinks. OMP asks for much thinking (`high`) when the server knows such levels, the others leave it to the server. Add the option of each agent when that matters for your model.

`run-eva.sh`. `eva run` tells the numbers of this request. It stops after 20 steps unless you give it more. The Turbo level holds only in the private folder. Leave the terminal open while it measures: Eva raises no level for a job that nobody started, for example one that `nohup` keeps after you signed out.

```sh
#!/bin/sh
export EVA_HOME="$EVAL_SESSION_DIR/eva"
result="$EVAL_SESSION_DIR/eva-$EVAL_TURN.json"
again=--continue
if [ "$EVAL_TURN" = 1 ]; then
  again=
  eva level turbo --confirm turbo >/dev/null
fi
eva run "$1" --json $again --allow all --no-web --no-kits --max-steps 400 \
  --provider local --server "$SERVER" --model "$MODEL" --window "$WINDOW" </dev/null >"$result"
code=$?
jq '.usage + {tool_calls}' "$result" >"$EVAL_USAGE_FILE"
jq -r .answer "$result"
exit $code
```

`run-goose.sh`. Goose tells the total of the session. It allows all tools by default.

```sh
#!/bin/sh
export GOOSE_PATH_ROOT="$EVAL_SESSION_DIR/goose" GOOSE_DISABLE_KEYRING=1 GOOSE_DISABLE_SESSION_NAMING=true
export GOOSE_CONTEXT_LIMIT="$WINDOW"
export OPENAI_HOST="$SERVER" OPENAI_BASE_PATH=v1/chat/completions OPENAI_API_KEY=none
result="$EVAL_SESSION_DIR/goose-$EVAL_TURN.json"
again=--resume
[ "$EVAL_TURN" = 1 ] && again=
goose run --quiet --output-format json --name task $again \
  --provider openai --model "$MODEL" --text "$1" </dev/null >"$result"
code=$?
json() { sed -n '/^{/,$p' "$result"; }
json | jq '{session_total: true, requests: ([.messages[] | select(.role == "assistant")] | length),
  tokens_in: .metadata.input_tokens, tokens_cached: .metadata.cache_read_input_tokens,
  tokens_out: .metadata.output_tokens,
  tool_calls: ([.messages[].content[] | select(.type == "toolRequest")] | length)}' >"$EVAL_USAGE_FILE"
json | jq -r '[.messages[] | select(.role == "assistant") | .content[] | select(.type == "text").text] | last // ""'
exit $code
```

`run-omp.sh` and `run-pi.sh`. Both write every reply with its usage into the files of the session, in the same form. They share `chat-files.sh`.

```sh
# For run-omp.sh and run-pi.sh: $agent holds the settings of one task, $chat its conversation.
agent="$EVAL_SESSION_DIR/agent" chat="$EVAL_SESSION_DIR/chat"
mkdir -p "$agent"
model_file() {
  cat <<EOF
{"providers": {"box": {"baseUrl": "$SERVER/v1", "api": "openai-completions", "apiKey": "none",
  "models": [{"id": "$MODEL", "contextWindow": $WINDOW, "maxTokens": 32768}]}}}
EOF
}
usage() {
  find "$chat" -name '*.jsonl' -exec cat {} + | jq -s 'map(.message | objects | select(.role == "assistant")) as $replies
    | ($replies + . | map(.usage | objects)) as $used
    | {session_total: true, requests: ($used | length),
       tokens_in: ($used | map(.input + .cacheRead + .cacheWrite) | add),
       tokens_cached: ($used | map(.cacheRead) | add), tokens_out: ($used | map(.output) | add),
       tool_calls: ([$replies[].content[]? | select(.type == "toolCall")] | length)}' >"$EVAL_USAGE_FILE"
}
again=--continue
[ "$EVAL_TURN" = 1 ] && again=
```

```sh
#!/bin/sh
. "$(dirname "$0")/chat-files.sh"
model_file >"$agent/models.yml"
export PI_CODING_AGENT_DIR="$agent"
omp -p --model "box/$MODEL" --session-dir "$chat" --no-extensions --no-skills --no-title $again "$1" </dev/null
code=$?
usage
exit $code
```

```sh
#!/bin/sh
. "$(dirname "$0")/chat-files.sh"
model_file >"$agent/models.json"
pi -p --agent-dir "$agent" --provider box --model "$MODEL" --session-dir "$chat" --offline --no-mcp $again "$1" </dev/null
code=$?
usage
exit $code
```

OMP first sends a server that it does not know a short test question, sometimes several times. That is not in its files, so it is not counted.

`run-freehand.sh`. The last event of FreeHand holds the total of the session.

```sh
#!/bin/sh
export FREEHAND_HOME="$EVAL_SESSION_DIR/freehand"
result="$EVAL_SESSION_DIR/freehand-$EVAL_TURN.json"
again=--continue
if [ "$EVAL_TURN" = 1 ]; then
  again=
  mkdir -p "$FREEHAND_HOME"
  printf '{"context_window": %s}' "$WINDOW" >"$FREEHAND_HOME/config.json"
fi
freehand -p "$1" --json $again --provider openai-chat --api-base "$SERVER/v1" --model "$MODEL" </dev/null >"$result"
code=$?
jq 'select(.type == "result").usage | {session_total: true, requests: .model_calls, tokens_in: .input_tokens,
  tokens_cached: .cached_tokens, tokens_out: .output_tokens, tool_calls}' "$result" >"$EVAL_USAGE_FILE"
jq -r 'select(.type == "result").summary // ""' "$result"
exit $code
```

These agents can change files and run commands. Use programs you trust and put them in a sandbox. When you publish a comparison, name the model, the versions, the date, the number of repeats and the tasks that Eva lost.

## Memory of many agents

`eva-evals memory` shows what many agents cost the computer when they work at the same time. A scripted server on this computer gives each of them a conversation of 100,000 tokens, with a large file and long command output, and then lets them wait for an answer. No model runs and no account is used. Eva works in temporary folders.

```sh
eva-evals memory --eva-d target/release/eva-d --counts 0,1,8,32
```

The report has a row for every number of agents, once as Work sessions of Eva Native and once as [helpers](work.md#helpers-of-eva-native). Each cell holds the memory and the threads of all programs of the agent together: right after the large outputs, while all wait for the model, while the answers arrive, and when they are done. The last lines say what one more agent adds. Memory is what the system counts for the program: the footprint on a Mac, and the share of each program (PSS) on Linux. Use a release build for numbers to keep. **Ctrl-C** ends the measurement and every program it started.

`--places 4` lets the server answer only 4 requests at once, as a server of your own does. `--agent NAME=PROGRAM` measures another agent the same way. The program gets the request as its only argument and the server's address in `EVAL_SERVER`.

## Can a model use its own browser?

A separate check gives a model eight small made-up web pages: a form, a list with pages, a dialog in the way, a slow report, a table, a search, settings in tabs and a page that tries to mislead it. The page server decides whether a task was done, not the model's answer. It needs a model and an installed Chrome, Edge or Chromium, so it runs only when asked:

```sh
EVA_COMPUTER_USE_LANES=/path/lanes.toml \
  cargo test -p eva-runtime --test computer_use --locked -- --ignored --nocapture
```

The file holds `[[lanes]]` tables as in `eva.toml`. The check starts its own Eva in a temporary folder and approves the steps itself. Set `EVA_COMPUTER_USE_ROUNDS=3` to repeat every task, and `EVA_COMPUTER_USE_DAEMON` to a different `eva-d` to compare two versions.

## Switching parts of the harness in Eva itself

These parts are on by default:

- Everywhere: `keep_going`, `repair_arguments`, `edit_help`, `explain_printed_calls`, `reasoning_back`, `shell_line`, `steady_compaction` and `summary_in_place`.
- Also in `eva run`, `eva chat --local` and Work sessions: `core`, `work_context` and `folder_rules`. A Work session with **Ask for everything** leaves `core` out, because the model would look around with commands and each of them would ask you.

The names work in the programs people use, with `no_` before a name to turn it off:

- `eva run --tuning no_core "…"`, and `eva chat --local --tuning …`. The option is left out of `--help`.
- `eva-d`, for chats with Eva Native, Work sessions and routines: `tuning = ["no_shell_line"]` under `[harness]` in `eva.toml`. Restart Eva after a change.

With `folder_rules`, Eva reads the `AGENTS.md` or `CLAUDE.md` of a folder below the project when a step first touches that folder, and gives it to the model once, cut to a small part of the context window. The step then says `also read the rules in web/AGENTS.md`. These files guide the model. They never change what Eva asks you to approve, and a link out of the project is not followed. In `eva-d` this works in projects and Work sessions, not in other chats or routines.

Old names from earlier versions are ignored with a notice. A name that Eva never knew is refused, and the message lists the ones it knows.

## Adding tasks

Built-in tasks are plain TOML files in `crates/eva-evals/tasks/` (basic) and its folders `hard/`, `real/` and `long/`. See [crates/eva-evals/README.md](../crates/eva-evals/README.md) for the task format, supported check kinds, and how to register a new built-in task.
