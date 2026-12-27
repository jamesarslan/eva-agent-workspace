# Recommended local model

For agent work on your own computer, we recommend **Qwen4-35B-A3B-Pi-Agent**: a fine-tune of [Qwen/Qwen4-35B-A3B](https://huggingface.co/Qwen/Qwen4-35B-A3B) for coding agents and tool calling, under the Apache-2.0 licence.

> **Disclosure:** this model is a fine-tune made by Eva's author. Eva works with any OpenAI-compatible model server; nothing in Eva depends on this model.

- Ready-to-run model files (GGUF, with the fine-tune merged in): [`jamesarslan/Qwen4-35B-A3B-Pi-Agent-GGUF`](https://huggingface.co/jamesarslan/Qwen4-35B-A3B-Pi-Agent-GGUF)
- The fine-tune on its own, as adapters for the base model: [`jamesarslan/Qwen4-35B-A3B-Pi-Agent-LoRA`](https://huggingface.co/jamesarslan/Qwen4-35B-A3B-Pi-Agent-LoRA)
- How it was made: <https://jamesarslan.com/qwen4-pi-agent>

## Who it is for

- You want Eva's chat and routines to use a model that runs on your own computer, with no model service in between.
- You have a graphics card with at least 16 GB of memory and about 11.5 GB of free system memory besides, or an Apple silicon Mac with at least 24 GB (see the table below).
- You can install a recent `llama.cpp`: the model needs **llama.cpp b12992 or newer**. The engine that `eva engines install` puts in place today is llama.cpp b12633, which is older, and `eva serve` only starts models from Eva's built-in catalog. So for this model you start `llama-server` yourself, as shown below, and Eva connects to it.

On a smaller computer, `eva recommend` picks a model from Eva's built-in catalog instead; see [Local models](local-models.md).

As reported on the v2.0 model card, the merged model scores 81.55% across 992 public coding, reasoning, and agent tasks (matched precision) with +3.10 percentage points on deep-thinking tasks over the base model, and passes 59 of 63 tasks (93.7%) in Eva's built-in `eva-evals` harness suite.

## Which file fits your computer

The figures come from the model card. The GPU memory column assumes the `-ot per_layer_token_embd=CPU` option in the `llama-server` command below, which keeps a large lookup table in system memory instead of on the graphics card.

| Tier | File | Size on disk | GPU memory | Suggested hardware |
|---|---|---:|---|---|
| `UD-IQ3_XXS` | `Qwen4-35B-A3B-Pi-Agent-UD-IQ3_XXS.gguf` | 27.15 GB | about 15.6 GB, plus 11.5 GB system memory | 16–20 GB GPU (RTX 4070 Ti Super, 5070 Ti) or Apple silicon with 24–32 GB |
| `UD-IQ4_XS` | `Qwen4-35B-A3B-Pi-Agent-UD-IQ4_XS.gguf` | 31.93 GB | about 20.4 GB, plus 11.5 GB system memory | 24 GB GPU (RTX 3090, 4090) or Apple silicon with 36 GB |
| `UD-Q4_K_XL` | `Qwen4-35B-A3B-Pi-Agent-UD-Q4_K_XL.gguf` | 35.71 GB | about 24.2 GB, plus 11.5 GB system memory | 32 GB GPU (RTX 5090) or Apple silicon with 48 GB |
| `UD-Q5_K_XL` | `Qwen4-35B-A3B-Pi-Agent-UD-Q5_K_XL.gguf` | 38.39 GB | about 26.9 GB, plus 11.5 GB system memory | 32 GB GPU (with a shorter context), Apple silicon with 48 GB, or an A6000 |
| `Q6_K` | `Qwen4-35B-A3B-Pi-Agent-Q6_K.gguf` | 41.25 GB | about 29.7 GB, plus 11.5 GB system memory | 48–64 GB unified memory, or two 24 GB GPUs |
| `Q8_0` | `Q8_0/Qwen4-35B-A3B-Pi-Agent-Q8_0-00001-of-00002.gguf` and `Q8_0/Qwen4-35B-A3B-Pi-Agent-Q8_0-00002-of-00002.gguf` | 59.99 GB | about 38.5 GB, plus 21.5 GB system memory | 64–96 GB unified memory, A100 80 GB or H100 |
| Vision projector (optional) | `mmproj-BF16.gguf` | 0.90 GB | about 0.9 GB | Only needed if you want to send images |

## 1. Download the model

With the Hugging Face command-line tool (`hf`), download the file for your tier. This example takes `UD-IQ4_XS` for a 24 GB graphics card; replace the file name for another tier.

```sh
hf download jamesarslan/Qwen4-35B-A3B-Pi-Agent-GGUF \
  Qwen4-35B-A3B-Pi-Agent-UD-IQ4_XS.gguf \
  mmproj-BF16.gguf \
  --local-dir ./models/qwen4-pi
```

`mmproj-BF16.gguf` is the optional vision projector. Leave it out here, and leave out the `--mmproj` line below, if you do not need images.

## 2. Start `llama-server` on this computer only

This is the command from the model card. `--host 127.0.0.1` keeps the server on this computer (loopback); nothing on your network can reach it. `--alias` is the model name Eva will ask for.

```sh
llama-server \
  --model ./models/qwen4-pi/Qwen4-35B-A3B-Pi-Agent-UD-IQ4_XS.gguf \
  --mmproj ./models/qwen4-pi/mmproj-BF16.gguf \
  --alias qwen4-35b-a3b-pi \
  --host 127.0.0.1 --port 10540 \
  -ngl 99 -c 65536 --flash-attn on --jinja \
  --load-mode mmap --lazy-mode on \
  -ot per_layer_token_embd=CPU \
  --spec-type draft-mtp --spec-draft-n-max 2 \
  --temp 1.0 --top-p 0.95 --top-k 20 --min-p 0.0
```

Check that Eva sees it. `eva endpoints` scans port `10540` automatically (or you can pass `http://127.0.0.1:10540/v1` directly):

```sh
eva endpoints
```

```text
http://127.0.0.1:10540/v1  llama.cpp server  models: qwen4-35b-a3b-pi  context: 65,536 tokens
```

## 3. Add it to Eva as a lane

A lane is one model Eva can use; Eva tries her lanes in order (see [Models and lanes](models-and-lanes.md)). Add the server under a short name of your choice, here `qwen4-pi`:

```sh
eva lanes add qwen4-pi --url http://127.0.0.1:10540/v1 --model qwen4-35b-a3b-pi
```

```text
Check passed: the service answered and offers model 'qwen4-35b-a3b-pi'.
Added lane 'qwen4-pi' (http://127.0.0.1:10540/v1, model 'qwen4-35b-a3b-pi', key: none) to /home/user/.eva-runtime/eva.toml.
The daemon reads its settings when it starts. Restart it with `eva service restart` (or restart `eva-d` if you run it directly).
```

Then restart Eva so she reads the new lane:

```sh
eva service restart
```

`eva lanes add` checks the address before it saves anything. If the server is not running yet, start it first, or pass `--no-check`.

## 4. Make it answer first, with a backup

A lane you add goes to the end of the list. Put the local model first in the settings file, then restart Eva:

```sh
eva lanes move qwen4-pi --first
eva service restart
```

Or, while Eva runs, without a restart (Eva keeps this choice across restarts; `eva lanes order --reset` goes back to the file's order):

```sh
eva lanes use qwen4-pi
```

Keep at least one other lane after it as a backup. When the local model does not answer (for example, the server is stopped or the request times out), Eva moves on to the next lane in the order. One choice is a model service with its key kept in your system's credential vault (Eva asks for the key, and the input is hidden):

```sh
eva lanes add cloud --service openrouter --model <MODEL> --key-from-vault
```

A command-line model tool can be a backup too: add a `[[lanes]]` entry with `kind = "cli"` to `eva.toml` (see [Supported lane kinds](models-and-lanes.md#supported-lane-kinds)). To let a backup look things up but not start work or send anything, set `read_only = true` on its entry (see [Read-only backup lanes](models-and-lanes.md#read-only-backup-lanes-and-moving-to-the-next-lane)).

Check the result:

```sh
eva lanes order
```

```text
New chats start with qwen4-pi. If it does not answer, the next one takes over.
Models Eva uses, in order:
  1. qwen4-pi (OpenAI-compatible server, qwen4-35b-a3b-pi): default for chats
  2. cloud (OpenAI-compatible server, <MODEL>)
This is the order in Eva's settings file.
```

The web interface shows and changes the same order in Models, below the default for chats.

## Licence

The model is published under the Apache-2.0 licence; see the model cards on Hugging Face. It is not part of Eva and is not included in Eva's release bundles or container image.
