# Packs

A pack is a bundle of local pieces for one kind of work: a local model runner, a local model matched to your computer's memory, and starter-kit helper files. Eva downloads nothing until you choose a pack and confirm its plan.

## The five packs

| Pack ID | Name | What it sets up | Typical download size (when downloading own model) |
|---|---|---|---|
| `paid-chat` | Just chat with models I already pay for | Marks the pack ready for cloud accounts you already use. | No download (`0 B`) |
| `private-chat` | Private chat on this computer | Local model runner, a small quick local model, and the `general` starter kit. | Varies by computer (~2.7–7.5 GB) |
| `coding-helper` | Coding helper | Local model runner, a code-suited local model, and the `web` and `python-data` starter kits. Suggests `github` and `context7` plugins (not installed automatically). | Varies by computer (~5.7–11.0 GB) |
| `research-reading` | Research and reading | Local model runner, a large-context local model, and the `research-writing` starter kit. Suggests `brave-search` and `notion` plugins and optional page reading. | Varies by computer (~5.7–11.0 GB) |
| `recording-notes` | Notes from recordings | Local model runner, a small quick local model, and the `general` starter kit. Suggests `notion` and optional speech to text. | Varies by computer (~2.7–7.5 GB) |

All download and file sizes are shown in decimal units (`1 GB = 1,000,000,000 bytes`, `1 MB = 1,000,000 bytes`). Download sizes depend on the hardware `eva hardware` detects on your computer because Eva picks a model from its catalog that fits your memory. For example, on a computer with 16 GiB of GPU memory (when downloading its own model), `private-chat` and `recording-notes` download `7.5 GB` (`36.9 MB` for the local model runner plus `7.5 GB` for `Qwen3.5-9B Q6_K`), while `coding-helper` and `research-reading` download `11.0 GB` (`36.9 MB` for the runner plus `10.9 GB` for `Qwen3.8-27B UD-IQ3_XXS`). On a smaller computer, Eva picks a smaller model.

Suggested plugins are never installed automatically. You add them yourself with `eva plugins add` if you want them.

## When a model already answers on this computer

If an OpenAI-compatible local model server (such as `llama-server` or Ollama) is already answering on loopback, `eva packs`, `eva packs plan`, and `eva packs setup` reuse that running server instead of downloading a second runner and model. In that case `eva packs` shows `no download` for the local-model packs and copies only the pack's starter kits.

To download and install Eva's own local model runner and catalog model anyway, pass `--download-own-model`:

```sh
eva packs plan private-chat --download-own-model
eva packs setup private-chat --download-own-model
```

## Commands

List all five packs, their state on this computer, and the download size each needs:

```sh
eva packs
```

Show one pack's description, model kind, starter kits, and suggested plugins:

```sh
eva packs show private-chat
```

Print the exact step-by-step plan and download size for your computer without changing anything on disk:

```sh
eva packs plan private-chat
eva packs plan private-chat --download-own-model
```

Show the plan, ask once, and set up the pack:

```sh
eva packs setup private-chat
```

Useful flags for `eva packs setup`:

- `--yes` — apply the plan without asking for confirmation.
- `--download-own-model` — download Eva's own runner and catalog model even if a local model server is already answering on this computer.
- `--without-local-model` — copy only the pack's starter kits without downloading a local model or model runner.

Remove a pack after listing what will be deleted and what will stay:

```sh
eva packs remove private-chat
```

Pass `--yes` to skip the confirmation prompt. Removal deletes only files owned exclusively by that pack. Files shared with another installed pack (such as the local model runner or a shared model file) stay on disk. Your settings, sessions, and `packs.json` are never deleted.

## Stopping and continuing a download

Press `Ctrl-C` during `eva packs setup <id>` to stop cleanly (exit code `130`). Eva saves the steps that already finished in `<EVA_HOME>/packs.json` and leaves completed files in place.

To continue later, run the same command again:

```sh
eva packs setup <id>
```

Eva skips steps that are already done and downloads only what is left.

## What "partly set up" means

`eva packs` shows one of three states for each pack:

- `not set up` — the pack has no record in `<EVA_HOME>/packs.json`.
- `ready` — the pack finished setup and every planned file and required setting is in place.
- `partly set up` — the pack has a record in `<EVA_HOME>/packs.json`, but something is still left to do:
  - For local-model packs, setup was stopped before finishing or one or more planned files are missing from disk. Run `eva packs plan <id>` to see which steps remain, or `eva packs setup <id>` to finish them.
  - For `paid-chat`, there is nothing to download, so `eva packs setup paid-chat` records the pack immediately — but `eva packs` shows `partly set up (1 left)` with `Next: Add a paid model account in Settings` until at least one paid model account or lane (for example a Vertex AI or remote API lane in `<EVA_HOME>/eva.toml` or `settings.toml`) is configured.
