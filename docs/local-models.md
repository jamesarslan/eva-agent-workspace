# Local models

This page shows the steps to go from nothing to a chat on a model that runs on this computer.

The steps below use models from Eva's built-in catalog. For a computer with a 16 GB graphics card or more (or an Apple silicon Mac with 24 GB or more), see also [Recommended local model](recommended-local-model.md): a fine-tune for agent work that you run with your own `llama-server` and add to Eva as a lane.

## 1. Check your hardware

See what processor, memory, GPU, and compute backend Eva detects:

```sh
eva hardware
```

```text
Processor: AMD Ryzen 5 9600X 6-Core Processor (12 cores)
Memory:    30.88 GiB total, 16.08 GiB free
GPU:       AMD Radeon RX 9070/9070 XT/9070 GRE — 15.92 GiB (8.76 GiB free) (from sysfs)
Backend:   vulkan
```

## 2. Get a model recommendation

Ask Eva which model from the built-in catalog fits this computer:

```sh
eva recommend
```

```text
Detected: ram_gib = 30.88 GiB; backend = vulkan; vram_gib = 15.92 GiB; free_vram_gib = 8.76 GiB; gpu_vendor = amd
Given:    none
Assumed:  catalog = built-in (29 entries)
Backend:  vulkan (sized for vulkan)
Budget:   14.42 GiB usable of 15.92 GiB GPU memory (GPU memory minus the larger of 1.5 GiB and 8%)
Pick:     Qwen3.8-27B UD-IQ3_XXS (llama.cpp, 32,768 tokens context, fit: comfortable)
Reason:   Fits this GPU: it needs about 12.2 GiB at 32K context, and a model can use 14.4 of the 15.9 GiB of GPU memory here. A suggestion that has not been run on this hardware.
Alternatives:
  - Inkling 2 Mini UD-IQ3_XXS (llama.cpp, 16,384 tokens context, fit: comfortable)
  - Qwen3.5-9B Q6_K (llama.cpp, 32,768 tokens context, fit: comfortable)
Warning:  Only 8.8 GiB of GPU memory is free right now; close other GPU apps before you start this model.
```

## 3. Plan and install the local model engine

Preview which `llama.cpp` build Eva will download for your hardware without changing anything:

```sh
eva engines plan
```

```text
Build:     Vulkan (llama.cpp b12633) — graphics: AMD Radeon RX 9070 XT (RADV GFX1201)
Why:       AMD GPU detected, so the Vulkan build is used.
Target:    /tmp/eva-demo/eva-home/runtime/llama-native-b12633
Files:
  - llama-b12633-bin-ubuntu-vulkan-x64.tar.gz (36.9 MB, to download)
Total:     36.9 MB to download.
```

Download, verify, and install the engine (pass `--backend <BACKEND>` to override the chosen backend, or `-y` / `--yes` to skip the prompt):

```sh
eva engines install
```

## 4. List and download a model

List models in the built-in catalog and see which ones are on disk:

```sh
eva models
```

```text
try-qwen3.5-4b           2.7 GB  needs 3.6 GiB (cuda/vulkan/cpu)           not on disk  (Qwen3.5-4B Q4_K_M)
metal-try-qwen3.5-4b     2.7 GB  needs 5.9 GiB (metal)                     not on disk  (Qwen3.5-4B Q4_K_M)
cpu-32-qwen3.5-9b        5.7 GB  needs 32 GiB (cpu)                        not on disk  (Qwen3.5-9B Q4_K_M)
gpu-8-qwen3.5-9b         5.7 GB  needs 8.0 GiB (cuda/vulkan)               not on disk  (Qwen3.5-9B Q4_K_M)
gpu-12-qwen3.5-9b-q6     7.5 GB  needs 12 GiB (cuda/vulkan)                not on disk  (Qwen3.5-9B Q6_K)
gpu-16-qwen3.8-iq3      10.9 GB  needs 16 GiB (cuda/vulkan)                not on disk  (Qwen3.8-27B UD-IQ3_XXS)
...
```

Download and verify one model by its catalog ID (for example, the model recommended above). Set `EVA_HUB_TOKEN` for gated models on the hub:

```sh
eva models get <ID>
```

## 5. Start the local model server

Preview the `llama-server` command line without starting anything:

```sh
eva serve --dry-run
```

When no model is downloaded yet, Eva tells you what to fetch first:

```text
No models are downloaded yet. Run `eva models get gpu-16-qwen3.8-iq3` (or `eva models` to list options).
```

Once an engine and model are installed, start the managed local server on loopback (`127.0.0.1`, default port `10532`), inspect it, read its logs, or stop it:

```sh
eva serve [MODEL] [--port <PORT>] [--context <CONTEXT>]
eva serve status
eva serve logs [--lines <LINES>]
eva serve stop
```

When no managed server is running, `eva serve status` prints:

```text
Status:  not running
```

## 6. Check running endpoints

Verify that Eva sees the running server on loopback:

```sh
eva endpoints
```

When a local server is answering:

```text
http://127.0.0.1:8081/v1  llama.cpp server  models: Qwen3.5-9B  context: 65,536 tokens
```

When no server is answering on loopback:

```text
No running model servers found on this machine.
```

The scan looks at the usual ports of local model servers. For a server on another port, give its address, for example `eva endpoints http://127.0.0.1:10540/v1`.

## 7. Use the server as a lane

For terminal chat (`eva chat` and `eva run`), Eva scans loopback automatically when `model.provider` is `local` (the default).

For the background service (`eva-d`), `eva setup` adds a running local model server as a lane during first-time setup. To add a running local model server as a lane after setup, run `eva lanes add NAME --url ADDRESS --model MODEL`, for example `eva lanes add local --url http://127.0.0.1:8080/v1 --model my-model`.

See [Models and lanes](models-and-lanes.md) for how `eva-d` routes chat across `[[lanes]]` in `eva.toml`. [Recommended local model](recommended-local-model.md#4-make-it-answer-first-with-a-backup) shows how to make a local model answer first, with another lane as a backup.
