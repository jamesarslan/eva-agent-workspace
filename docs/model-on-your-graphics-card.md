# A model on your own graphics card

**Use it when** the code must not leave your computer, or when you do not want to pay for each question. 16 or 32 GB of graphics memory are a good size. Without such a card you can try the same way with a small model.

**A model already runs here,** in LM Studio, Ollama, vLLM or llama.cpp? Then type `eva` in the folder of your project. She finds it and offers it to you, and you need nothing below. When Eva has another model already, Ctrl+X shows the list.

Otherwise three commands. The first one fetches llama.cpp, the program that runs the model:

```sh
eva engines install
eva models get gpu-16-qwen3.8-iq3
eva serve gpu-16-qwen3.8-iq3
```

Put the name for your card in the last two:

| Your card | Name | Download | Holds at once |
|---|---|---|---|
| 16 GB | `gpu-16-qwen3.8-iq3` | 10.9 GB | 32,768 tokens |
| 32 GB, NVIDIA | `cuda-32-qwen3.8-pi` | 18.0 GB | 131,072 tokens |
| 32 GB, AMD | `vulkan-32-qwen3.8-q4` | 17.7 GB | 65,536 tokens |
| none, only to try | `try-qwen3.5-4b` | 2.7 GB | 16,384 tokens |

`eva recommend` looks at your computer and says what fits. `eva models --all` lists the rest, also for a Mac.

## What you see

This is the small model on a processor, without a graphics card:

```text
Saved and verified: …/Qwen3.5-4B-Q4_K_M.gguf
OK Local model server is ready at http://127.0.0.1:10532
  Model:   try-qwen3.5-4b
  Context: 16384 tokens
```

Tell Eva once about the model, here under the name `card`. Behind `--model` stands the name that `eva serve` showed:

```sh
eva lanes add card --url http://127.0.0.1:10532/v1 --model try-qwen3.5-4b
```

Then ask, with the number that stood behind **Context**:

```sh
eva run --lane card --window 16384 "Which test in this project fails?"
```

```text
The failing test is:

"a coupon lowers the goods, not the shipping"
• File: test/cart.test.js
• Expected: 1390
• Actual: 1341

● Done · 1 min 17 s · 6 steps · free
```

`free` at the end of the line: this answer cost nothing. A model for a 16 or 32 GB card knows more than this small one, and a card is much faster than a processor.

`eva serve stop` gives the memory back.

## When it goes differently

**Not enough memory.** Close other programs that use the card. `eva recommend` says how much is free, where the driver tells.

**`This computer has no usable credential vault for the model server key.`** That happens on servers and in containers. `eva serve NAME --no-key` starts the model without a key. Every program on this computer can then use it.

**A running model is not found.** `eva endpoints` looks at the usual ports of this computer, and `eva endpoints ADDRESS` at another one. In LM Studio, switch on its server under **Developer**.

**The card is in another computer.** Start the model there and [bring its port here over SSH](machines.md#forwarding-a-model-server-port).

## Next

- [Which model, and how good it is](recommended-local-model.md)
- [Local models in full](local-models.md)
