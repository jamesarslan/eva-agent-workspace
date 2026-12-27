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

## Save a prompt in Eva

1. Open **Settings → General → Templates → Manage templates**. Choose **New template** or open a starter and choose **Duplicate**.
2. Name it **Shift handoff** and enter `Tell {team} what changed, what remains and which checks passed. Use only these notes. {notes}` as the prompt.
3. Choose **Save template**. Fill in the two questions and select **Preview prompt**. Check the result before you copy it or put it into a draft.

In Chat, a Work task or follow-up, New Run or a local factory task, use the **Insert a template** button or type `/template handoff` and press Enter. You can also use `/` alone or `/mall handoff`. Move through matches with the arrow keys and press Enter to open one. **Append to draft** keeps what you had typed. Escape goes back or closes the picker. Inserting a prompt never sends it, starts a task or changes permissions.

Use **Personal** to find saved prompts. Open one and choose **Edit** to update or delete it. Deletion asks again. Duplicating a starter keeps its category, setup checks and defaults. Filled answers stay out of the copy. Choose **Show all** to see Work recipes and Build jobs as well as Chat starters.

A name like `{next_step}` creates a required question. Repeat it to reuse one answer. Use English letters, digits, underscores and hyphens, beginning with a letter or underscore. For literal braces, write `{{next_step}}`. A prompt can have up to 16 different questions.

**Where it lives.** Eva writes a standard TOML file to `<EVA_HOME>/templates/` on the computer serving the page. Other owners of that Eva server can read it. The CLI sees it with `eva templates list`. Files you write or change by hand are available to duplicate. The editor leaves the originals alone. Reopen a template if someone else changed it first.

Keep secrets out of prompts and answers. The app blocks recognized secrets and protected placeholders, but it cannot recognize everything. Preview uses the connected Eva server. Once you send the draft, its contents go to the agent or model you selected.

## A first run in English or Swedish

In Chat, enter `/settings Teach Eva a task` or `/inställningar Lär Eva en rutin` and open **Draft a skill**. Bring two short, redacted examples. Eva asks the model to find the repeated steps, draft a reusable skill and suggest a test. Read the result and try it with made-up data before installing anything.

| What you want to do | Template | What to bring |
|---|---|---|
| Learn a new codebase | [project-first-check](../crates/eva-templates/templates/project-first-check.toml) | A project folder and the check you want to find |
| Find files you can rebuild | [cleanup-review](../crates/eva-templates/templates/cleanup-review.toml) | A folder and candidate paths. The review asks to leave all files in place. |
| Compare competing claims | [compare-evidence](../crates/eva-templates/templates/compare-evidence.toml) | A question and two short observations |
| Describe a repeatable task | [draft-skill](../crates/eva-templates/templates/draft-skill.toml) | Two examples that show the changing inputs and the expected result |
| Switch agents | [agent-handoff](../crates/eva-templates/templates/agent-handoff.toml) | Current goal, changes and checks |
| Learn from a bug fix | [debugging-lesson](../crates/eva-templates/templates/debugging-lesson.toml) | Symptom, cause and test result. Review the draft before saving any lesson to memory. |
| Check a responsive layout | [layout-review](../crates/eva-templates/templates/layout-review.toml) | One task and observations from a desktop and a phone |

These commands only print prompts. You can try them before choosing a model.

```sh
eva templates use project-first-check --print --set 'goal=Vilket test kan jag köra lokalt?'
eva templates use cleanup-review --print --set 'targets=build/ and generated/'
eva templates use compare-evidence --print --set 'question=Is the new import faster?' --set 'first=50 rows in 3 ms' --set 'second=500 rows in 20 ms'
eva templates use draft-skill --print --set 'examples=Måndag. Sortera rader efter år och markera tomma årtal. Fredag. Sortera fler rader efter år och markera tomma årtal.'
```

The templates ask for a reply in the language of your input. The quality of the reply depends on the selected model. Review the filled text and any proposed commands before running them.

## Release, support and handoff work

These starters keep one format from week to week. Each one says where it must stop and wait for you.

| What you want to do | Template | What to bring |
|---|---|---|
| Move a tested build from one branch to the next | [promote-release](../crates/eva-templates/templates/promote-release.toml) | The branches, the exact revision and the checks that must pass |
| Give testers a guide | [tester-guide](../crates/eva-templates/templates/tester-guide.toml) | The live revision, the revision to test and where testers open it |
| Write notes for each reader | [release-notes-audiences](../crates/eva-templates/templates/release-notes-audiences.toml) | The merged changes, what is confirmed live and the release date |
| Sort an alert | [alert-triage](../crates/eva-templates/templates/alert-triage.toml) | The copied alert, what the service does and what changed recently |
| Sort tickets | [ticket-triage](../crates/eva-templates/templates/ticket-triage.toml) | The copied tickets with their numbers and the live version |
| Show a release to someone | [release-walkthrough](../crates/eva-templates/templates/release-walkthrough.toml) | The release note and who will watch |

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
