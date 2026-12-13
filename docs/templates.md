# Template gallery

Try the [worked recipes](recipes.md) or inspect a template from your terminal.

```sh
eva templates list
eva templates list --kind factory
eva templates show meeting-actions
eva templates use meeting-actions --set 'notes=The editor will review the draft.' --print
```

`show` lists the source, setup, questions and prompt. Use `--set name=value`
once per answer or let Eva ask for one line at a time. Blank answers use a
default if available. Eva reports any unanswered required questions.

## What happens when you use a template

`--print` previews the filled words. With `--json`, Eva returns the filled
text, suggested command and setup status. Neither option starts a task.
Without either flag, the built-ins behave as follows.

| Kind | Example | What the CLI does |
|---|---|---|
| Chat | `meeting-actions`, `release-evidence` | Starts `eva chat` and sends the filled prompt to your configured model. |
| Work | `meeting-notes`, `morning-brief` | Prints a suggested task or routine command and any missing setup. |
| Factory | `bug-to-regression` | Prints a suggested factory run using the first saved name or `NAME` as a placeholder. |

Ready means the declared prerequisites were found. Verify the actual model,
folder, check commands and [permissions](safety.md) yourself. Prompt text
cannot enforce a permission boundary. Review commands before use and keep
copied reports or logs out of executable shell text. The [factory example](recipes.md#turn-a-bug-report-into-a-regression-test)
passes the prompt as one quoted argument.

## Save your own starter

Save this as `handoff.toml` in a working folder. Keep the ID unique unless
you intend to replace a built-in.

```toml
id = "handoff"
title = "Draft a handoff"
description = "Separate completed work from the next step."
kind = "chat"
level = "chat"
words = "Draft a handoff for {audience} using only these notes. Mark missing details as unknown. Leave it here for review. {notes}"

[[blanks]]
name = "notes"
question = "What changed and what still needs work?"

[[blanks]]
name = "audience"
question = "Who will pick this up?"
default = "the next shift"
```

Run `eva templates check handoff.toml`. Once it passes, put the file in
`<EVA_HOME>/templates/` inside [Eva's data folder](maintenance.md#backing-up-and-migrating-eva_home).
Create the folder if needed. Run `eva templates show handoff` to verify its source.
Eva skips invalid files and reports them in the plain-text list.

Each `{name}` in `words` needs one matching `[[blanks]]` entry. Write
`{{name}}` for literal braces. Eva inserts answers once, so braces in pasted
text stay intact. See the [bug report template](../crates/eva-templates/templates/bug-to-regression.toml)
for an example of setup requirements and the [gallery API](api-newer.md#templates-gallery)
for rendering from an app.
