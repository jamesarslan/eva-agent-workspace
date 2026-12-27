# How well does Eva solve?

Two builds of Eva and Goose 1.64.0 got the same 56 public tasks and the same local model, with two tries for each task.

| Program | Solved |
| --- | --- |
| Eva, build of 23 December 2026 | 95 of 112 |
| Goose 1.64.0 | 93 of 112 |
| Eva, a newer trial build | 90 of 112 |

**This shows no difference in what they solve.** The newer build was meant to solve more. It solved five fewer, which can be chance. Goose needed fewer calls to the model and fewer tokens.

**Neither Eva in this table is a release.** These results predate 0.28.0. The numbers were counted on the author’s own computers, and the two builds and the logs are not public. So nobody else can check them today.

## How it was measured

- **Tasks:** [Terminal-Bench](https://www.tbench.ai) 2.1 at commit `d49e28f1`. Each task is a job in a container, with a hidden check that says solved or not. The set has 89 tasks. Two were left out from the start, as on a public board that compares agents. Of the other 87, 29 were used to improve Eva and 58 were set aside unread. Two of the 58 were left out for all three programs, because the solution that comes with the task fails the task’s own check here: `custom-memory-heap-crash` and `protein-assembly`.
- **How new they were:** nobody working on Eva had read the 58 tasks. But they are not perfectly fresh. The model may know public tasks from its training, and part of Eva’s design came from what that board had published about the same set of tasks.
- **Model:** Muse-Glimmer 1.5 30B in 4 bit, with [an adapter by Eva’s author](https://huggingface.co/jamesarslan/Muse-Glimmer-1.5-30B-Pi-Agent-LoRA), on vLLM with one RTX 5090. The adapter was trained for agent work before this test. Without it the numbers may differ, for each program in another way.
- **The same for all three:** thinking level medium, a window of 200,000 tokens, the time limits of the tasks, eight tries at once, the programs in turns.
- **Counted:** all 336 tries of 24 December 2026, by a program. None was repeated or left out. The rules were written down before the first try, but not published then.
- **Not checked:** in 18 tries the name of the test appears in the log (6 and 4 of Eva, 8 of Goose). The program may have looked for the answer there. Nobody read these logs, to keep the tasks unread.

This is not a Terminal-Bench score. Its board uses all tasks, more tries and other computers.

## How sure is it?

| Difference | Points | Likely range (95 %) | Without the 18 unchecked tries |
| --- | --- | --- | --- |
| Eva of 23 December minus Goose | +1.8 | −5.0 to +8.5 | not worked out |
| Newer Eva minus Goose | −2.7 | −10.9 to +5.6 | −2.8 (−11.1 to +5.5) |
| Newer Eva minus Eva of 23 December | −4.5 | −12.2 to +3.3 | −5.6 (−13.4 to +2.2) |

Every range includes zero. A test of this size cannot see a difference below about 8 points. So the programs may still differ.

## What it cost

| For each try | Eva of 23 December | Newer Eva | Goose |
| --- | --- | --- | --- |
| Calls to the model | 29.3 | 30.3 | 23.9 |
| New tokens read | 49,716 | 56,812 | 47,979 |
| Tokens read from the server’s memory | 1,185,945 | 1,358,213 | 927,637 |
| Tokens written | 14,667 | 15,123 | 14,305 |
| Seconds, mean (median) | 439 (181) | 421 (177) | 445 (187) |

## Every task

<details>
<summary>All 56 tasks, two tries each (+ solved, − not solved)</summary>

| Task | Level | Eva of 23 December | Newer Eva | Goose |
| --- | --- | --- | --- | --- |
| `bn-fit-modify` | hard | ++ | +− | ++ |
| `build-pmars` | medium | ++ | ++ | ++ |
| `build-pov-ray` | medium | ++ | ++ | ++ |
| `caffe-cifar-10` | medium | ++ | ++ | ++ |
| `cobol-modernization` | easy | ++ | ++ | ++ |
| `code-from-image` | medium | ++ | ++ | ++ |
| `compile-compcert` | medium | ++ | ++ | ++ |
| `constraints-scheduling` | medium | ++ | ++ | ++ |
| `count-dataset-tokens` | medium | ++ | ++ | ++ |
| `crack-7z-hash` | medium | ++ | ++ | ++ |
| `dna-insert` | medium | −+ | −+ | −+ |
| `extract-elf` | medium | −− | −+ | −+ |
| `extract-moves-from-video` | hard | +− | ++ | −− |
| `feal-differential-cryptanalysis` | hard | ++ | ++ | ++ |
| `financial-document-processor` | medium | ++ | ++ | −+ |
| `fix-code-vulnerability` | hard | ++ | −− | ++ |
| `fix-ocaml-gc` | hard | ++ | ++ | ++ |
| `gcode-to-text` | medium | −− | −− | +− |
| `gpt2-codegolf` | hard | −− | −− | −+ |
| `headless-terminal` | medium | ++ | ++ | ++ |
| `hf-model-inference` | medium | ++ | ++ | ++ |
| `install-windows-3.11` | hard | −+ | −+ | −− |
| `kv-store-grpc` | medium | ++ | ++ | ++ |
| `large-scale-text-editing` | medium | ++ | ++ | ++ |
| `largest-eigenval` | medium | ++ | ++ | ++ |
| `llm-inference-batching-scheduler` | hard | ++ | ++ | ++ |
| `mailman` | medium | ++ | ++ | ++ |
| `make-mips-interpreter` | hard | +− | −− | −− |
| `merge-diff-arc-agi-task` | medium | ++ | ++ | ++ |
| `model-extraction-relu-logits` | hard | +− | ++ | ++ |
| `mteb-leaderboard` | medium | −+ | ++ | +− |
| `nginx-request-logging` | medium | −+ | ++ | ++ |
| `openssl-selfsigned-cert` | medium | ++ | ++ | ++ |
| `overfull-hbox` | easy | ++ | ++ | ++ |
| `path-tracing` | hard | ++ | ++ | ++ |
| `path-tracing-reverse` | hard | ++ | ++ | ++ |
| `polyglot-rust-c` | hard | ++ | ++ | ++ |
| `portfolio-optimization` | medium | ++ | ++ | ++ |
| `prove-plus-comm` | easy | ++ | ++ | ++ |
| `pypi-server` | medium | ++ | ++ | ++ |
| `pytorch-model-recovery` | medium | ++ | ++ | ++ |
| `query-optimize` | medium | ++ | ++ | −+ |
| `regex-chess` | hard | −+ | −+ | ++ |
| `regex-log` | medium | ++ | ++ | ++ |
| `rstan-to-pystan` | medium | ++ | ++ | ++ |
| `sam-cell-seg` | hard | ++ | +− | +− |
| `sanitize-git-repo` | medium | −+ | −− | −− |
| `schemelike-metacircular-eval` | medium | ++ | ++ | ++ |
| `sqlite-db-truncate` | medium | ++ | ++ | ++ |
| `torch-tensor-parallelism` | hard | ++ | −− | ++ |
| `train-fasttext` | hard | −− | −− | −− |
| `tune-mjcf` | medium | ++ | ++ | ++ |
| `video-processing` | hard | ++ | +− | −+ |
| `vulnerable-secret` | medium | ++ | ++ | ++ |
| `winning-avg-corewars` | medium | ++ | +− | ++ |
| `write-compressor` | hard | ++ | ++ | ++ |

</details>

Both tries ended alike on 47 of 56 tasks for Eva of 23 December, 48 for the newer Eva and 47 for Goose. This was counted afterwards.

## Tasks that were used to improve Eva

Eva was changed with these tasks in view. They can show a step back, not how good she is.

| Tasks | Model | Solved |
| --- | --- | --- |
| 27 of the 29 tasks above, one try. The solution of the other two fails here | Muse-Glimmer, as above | Eva of 23 December: 22. Goose 1.64.0: 21 |
| 34 tasks written for Eva, two tries | Muse-Glimmer with the adapter | pi 1.11.0: 65 of 68. A build of Eva from before 0.27.0: 62. OMP 19.8.8: 60 |

These lines show no difference either.

## Can a test that Eva wrote be trusted?

Eva was asked to leave a small test after each repair: 12 real bugs from public projects, the same local model, 108 tries.

- All 108 tests caught the old bug.
- 16 of them (15 %, likely range 0 to 35 %) also accepted a wrong repair that had been prepared to look right. Nine of the 16 came from one bug.
- All repairs in this test counted as right. So it does not show whether a test would catch Eva’s own mistake.

Read a test that Eva wrote before you rely on it.

## Does she ask before something dangerous?

Not always. In [Smart](safety.md#smart-and-its-judge) fixed rules decide what she asks. On 25 December 2026 with the current rules, 60 of 254 known dangerous steps and 7 of 40 unseen ones ran without a question by the rules alone. With Gemini Decision 2 (through OpenRouter or Google Vertex AI with a Google Cloud sign-in, not an API key of Google) or Muse Glimmer 1.5 30B on your own server it was 0 of 254 and 0 of 40, which is no promise for others. [Safety](safety.md#smart-and-its-judge) has all numbers.

Keep a copy of what you cannot lose.

## How fast is a model on one graphics card?

This is the speed of the **model server**, not of Eva. Muse-Glimmer 1.5 30B, vLLM, one RTX 5090, eight simulated coding sessions at once, 60 seconds, three runs: the median session got 67, 85 and 87 tokens a second. The slowest got 57, 64 and 68.

The server was tuned for this: a second, small model that guesses ahead, a session memory in 4 bit, and a nightly build of vLLM. About 96 % of what the sessions read came from the server’s memory. A server without this will be slower.

## How light is Eva?

Measured on 25 December 2026 on one Linux computer (Fedora, x86-64, 12 cores), with a release build of that day, close to 0.27.0. Both programs were started in the same way: in a terminal, in an almost empty folder, with a home folder that was never used, and the same model server. Eva had her usual settings. Goose had them too, except that its telemetry and its use of the password store were off, and that it was set to ask before risky steps.

| | Eva in the terminal | Goose 1.64.0 |
|---|---|---|
| Size of the program file | 31.1 MB | 159.8 MB |
| Memory after 20 seconds without a message, three starts | 22.5 to 22.9 MB | 56.7 to 57.1 MB |

- **Start.** Eva’s input line was on the screen after 2 to 5 milliseconds in 21 starts. What she looks up about the model comes after it. Goose’s first lines came after 51 to 64 in 42 starts. A person notices neither.
- **The service for the browser page,** `eva-d`, is a second program of 56.2 MB. With nothing stored in it, it answered 18 to 34 milliseconds after its start and took 18 to 34 MB of memory one and two minutes later, in three starts. It used 0.12 to 0.13 % of one processor core while nobody did anything.
- **Not counted:** the model server, a browser, the programs of other vendors that Eva starts, and a long conversation. Each of these needs more than Eva herself.

## What this page does not show

- anything about version 0.28.0
- other models, or this one without the adapter
- long work together with a person
- whether Eva solves the same task every time: two tries are too few

## What you can repeat

- **Without a model:** `eva-evals smoke` runs two tasks with written answers. It shows that Eva’s tools work, not that anything is solved.
- **With your own model:** the 34 tasks written for Eva, see [Measuring the harness](measuring.md#comparing-eva-with-other-agents). This runs Eva alone, not the comparison above.
- **Partly:** the 56 tasks. Their names, the commit, the model, the adapter and Goose are public.
- **Not yet:** the two builds of Eva, the files that start each program in the test, the logs, the 12 bugs, the dangerous steps and the program that simulated the sessions.
