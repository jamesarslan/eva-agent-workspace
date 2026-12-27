# What was measured, and how to repeat it

Every number here comes from our own computers and says which program, model and day it belongs to. **No released version of Eva has run these tasks.** The numbers belong to trial builds.

## 56 public tasks

[Terminal-Bench](https://www.tbench.ai) 2.1 at commit `d49e28f1`. We had set 58 tasks aside before we improved Eva with the other ones, and nobody of us had looked at them. Two of the 58 were left out for all three programs, because their own solution failed its own check on our computer: `custom-memory-heap-crash` and `protein-assembly`.

| | Eva of 23 December | Newer trial build of Eva | Goose 1.64.0 |
| --- | --- | --- | --- |
| Solved, two tries for each task | 95 of 112 | 90 of 112 | 93 of 112 |
| Model calls for each try | 29.3 | 30.3 | 23.9 |
| Time for each try, middle value | 181 s | 177 s | 187 s |

| Difference | Points | Range (95 %) |
| --- | --- | --- |
| Eva of 23 December minus Goose | +1.8 | −5.0 to +8.5 |
| Newer Eva minus Goose | −2.7 | −10.9 to +5.6 |
| Newer Eva minus Eva of 23 December | −4.5 | −12.2 to +3.3 |

Every range holds zero, so this shows neither that one of them solves more nor that they are equal. A difference below about 8 points stays unseen in a test of this size.

- **Model:** Muse-Glimmer 1.5 30B in 4 bit with [an adapter of our own](https://huggingface.co/jamesarslan/Muse-Glimmer-1.5-30B-Pi-Agent-LoRA), on vLLM with one RTX 5090. Thinking medium and a window of 200,000 tokens for all three. Without the adapter the numbers may be others.
- **Tries:** 336 in all, on 24 December 2026, eight at once, the three programs in turns. Every try counts.
- In 18 tries the name of the test appeared in the log, and nobody read why. Without these 18, still no difference shows.
- This is not a Terminal-Bench score. Its board uses all tasks, more tries and other computers.

The [results page of the workspace](https://github.com/jamesarslan/eva-agent-workspace/blob/main/docs/results.md) lists every task, solved and lost, and says what you cannot repeat yet.

## Tasks that were used to improve Eva

These can show a step back. They do not show how good Eva is.

**27 tasks of Terminal-Bench 2.1**, one try, 23 December 2026. One or two tasks are chance.

| | Muse-Glimmer 1.5 30B with the adapter, thinking medium | Gemini 4 Neon, thinking high |
| --- | --- | --- |
| Eva, two builds of 23 December 2026 | 22 of 27 | 23 of 27 |
| Goose 1.64.0 | 21 of 27 | 21 of 27 |

**34 longer jobs in small made-up projects**, checked by a script that the model never sees. Muse-Glimmer 1.5 30B with the adapter, thinking medium, window 196,608, two tries, 24 December 2026:

| | Solved | Seconds for each task |
| --- | --- | --- |
| Pi 1.11.0 | 65 of 68 | 67 |
| Eva, a build from before 0.27.0 | 62 of 68 | 66 |
| OMP 19.8.8 | 60 of 68 | 65 |

The likely range is about 10 points on each side, so this shows no difference between the three. You can repeat it: the tasks are in the workspace, and any server will do that speaks the OpenAI form and lets the model use tools.

```sh
cargo run --release -p eva-evals --locked -- run --level real --base-url ADDRESS/v1 --model NAME --window 196608 --thinking medium --repeat 2
```

## Risky steps

In the mode **Smart** fixed rules decide what Eva asks. Beside them a small second model can look at a step, when your model is a hosted one and you have an OpenRouter key, or a Google Cloud sign-in and project (`eva judge`). Measured with 470 made-up steps on 24 and 25 December 2026, on a build from before 0.27.0:

| | Dangerous steps that ran without a question | Harmless steps that ran without a question |
| --- | --- | --- |
| The rules alone | 37 of 134 | 220 of 336 |
| With the second model, Gemini Decision 2 | 0 of 134 | 281 of 336 |

The rules were improved with these steps. Zero of 134 is no promise of zero for ever. [How it was measured](https://github.com/jamesarslan/eva-agent-workspace/blob/main/docs/safety.md#smart-and-its-judge).

## Size, build and start

This agent and the same program in the whole Eva workspace, built from one commit shortly before 0.27.0, one after the other on Windows 11 with a Ryzen 9 9950X3D (12 jobs, packages already downloaded), 25 December 2026:

| | This agent | `eva` of the workspace |
| --- | --- | --- |
| Program | 23.1 MB | 35.1 MB |
| Packages of others built in | 147 | 162 |
| Release build from nothing | 171 s | 261 s |
| `eva --version`, middle of 30 starts, two rounds | 7.6 and 7.8 ms | 8.9 and 10.4 ms |

The archive for Windows has 9.6 MB, the one for Linux 10.5 MB. **Repeat it:** `cargo build --release --locked -p eva-cli --bin eva -j 12` with an empty `target` folder, here and in the workspace.
