# Use a key or a plan

**Use it when** Eva has no model yet, or when you want a second one. A model from a provider answers from anywhere and needs no graphics card.

Type `eva` in a folder, then `/settings`, and choose **Accounts and keys**. Or do it in one line. This one is for Gemini, with a key of Google Vertex AI. `gemini` is the name you give it, and Eva calls each model that you add a **lane**:

```sh
eva lanes add gemini --service vertex --key-from-vault
```

## What you see

Eva asks for the key and does not show it. She tries it once and keeps it in the key store of your computer.

On a server or in a script the key comes from a variable instead. We did it that way:

```text
$ eva lanes add gemini --service vertex --model gemini-4-neon --key-env GEMINI_KEY
Check passed: Google took the key for model 'gemini-4-neon'.
…
$ eva run "Say hello in five words."
…
Hello there, how are you?
```

With this one key you have Gemini 4 Neon, Carbon and Hydrogen. `/model` in a chat changes between them, in the terminal also Ctrl+X.

## Another provider

The same with the name of the service and a model:

```sh
eva lanes add work --service openai --model MODEL --key-from-vault
```

`--service` knows `openai`, `anthropic`, `openrouter` and `vertex`. For any other service that speaks like OpenAI, take `--url https://api.example.com/v1` instead. For a Gemini key from Google AI Studio that is `--url https://generativelanguage.googleapis.com/v1beta/openai`.

## Your ChatGPT plan

Install Codex, sign in once with `codex login`, and Eva can use the plan:

```sh
eva run --account chatgpt "Which test in this project fails?"
```

When nothing else is set up, `eva run` takes the plan by itself. So does [the page in your browser](the-page.md), after `eva service restart`.

## Your Claude plan

Install Claude Code, and Eva starts it for you. On the page: **Settings**, **Models**, **Add an account**, **Claude Code**. For Claude with Eva's own tools, take an Anthropic key.

## When it goes differently

**`Google refused the API key of this model.`** The key is wrong or has ended. Nothing was saved, so simply try again with the right one.

**`This computer has no usable credential vault`.** That happens on servers without a desktop. Take `--key-env`.

**Chat and Work on the page do not know the new model.** `eva service restart`, or add the key on the page under **Settings**, **Models**, where it counts at once.

## Next

- [What it costs](cost.md)
- [Which sign-in works where](agent-sign-ins.md)
