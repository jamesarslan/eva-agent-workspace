# Three recipes to try with Eva

These examples use a POSIX shell and sample data. Each `--print` command fills a
[template](templates.md) locally. You can inspect the prompt without a model,
daemon or connected account. Use redacted examples in your terminal because
command arguments can end up in shell history.

## Check meeting actions against the original notes

```sh
eva templates use meeting-actions --print \
  --set 'notes=We agreed to keep CSV. Design will review labels by Friday. Maybe add PDF later.'
```

Read the preview. To send it to your configured chat model, repeat the command
without `--print`. Compare the draft with the notes before assigning anything.

| What the notes say | What to keep |
|---|---|
| “We agreed to keep CSV.” | A decision |
| “Design will review labels by Friday.” | One action for Design, due Friday. Confirm the date before scheduling. |
| “Maybe add PDF later.” | A proposal with no commitment |

If you have audio instead, inspect `eva templates show meeting-notes`. That
recipe needs the `recording-notes` pack, a model with tools and access to local
speech recognition. The [pack](packs.md) alone does not provide transcription.
Check the recording against any uncertain quotes and approve the draft before sharing.

## Turn a bug report into a regression test

Use this when a user can show a bug but the suite still passes. If a test
already fails, try `eva templates show fix-failing-test`.

```sh
task=$(eva templates use bug-to-regression --print \
  --set 'report=Importing a CSV with only a header counts one data row.' \
  --set 'expected=Count zero data rows.')
printf '%s\n' "$task"
```

**Before running anything**, use `eva factory list` to match a saved Guarded
factory to the right Git folder. For a trusted Rust project with a lockfile,
`eva factory new --folder . --name demo-repo --check "cargo test --locked"`
offers to save a factory and run its baseline. Confirm only after reviewing
the folder and check command. Use the project's own check for other languages.

With `wb` installed, substitute your factory name and inspect the steps in the
same shell. The dry run prints the command without starting a worker.

```sh
eva factory show demo-repo --explain
eva factory run demo-repo "$task" --dry-run
```

Check the folder, worker, required checks and branch delivery. If they match,
remove `--dry-run` to start. Review the plan before approving edits. Inspect
the resulting diff and logs. For this example, a useful record would show
`cargo test --locked header_only` failing with **1 instead of 0**, the unchanged
test passing after the fix, and `cargo test --locked` passing. If the test
never reproduced the bug, ask for a smaller input before accepting a fix.

### If a task is already active

The CLI and web app share the same run records when they use the same Eva home. An identical active task in the same factory returns its existing factory run ID. Extra spaces at either end do not make a new task. With `--json`, look for `task_in_progress` and `active_run_id` (exit 2). A different task can start if there is capacity. A preview uses no slot.

Use `eva factory runs demo-repo` to see which runs are marked active and how
many starts count toward today's UTC limit. For one run, copy the inspection
command from the conflict (`inspect_command` in JSON). It uses the factory
run ID, which differs from the Workbench run ID. You can check it again after
the worker finishes.

Inspection only reads saved records. Exit 0 means the snapshot was read.
Exit 1 means missing or unreadable records or no matching run. Exit 2 means
invalid input. After an interruption, check the worker and its output before
retrying. A saved record alone cannot tell you whether the worker stopped.
Eva keeps unresolved runs active and blocks removal of the factory.

In **Build → Tasks and runs**, copy the factory record ID from **Last recorded
result**. Replace the sample ID in `eva factory runs demo-repo run-1700000000000-1`.
To check a Workbench run, use `wb list` and give its own ID to `wb status`.
A finished factory command can still leave a plan waiting for review.

## Check a release candidate

Paste the revision, change and actual check results from the reviewed run.
The prompt asks the model to review only what you paste.

```sh
eva templates use release-evidence --print \
  --set 'candidate=build 8' \
  --set 'evidence=Fix CSV row count. Require unit and import checks. Build 8 unit passed. Build 7 import passed.'
```

After review, repeat without `--print` to ask your chat model. **Hold build 8.**
The import check passed on build 7. Look up or rerun that check on build 8
and compare the result with the original log before approving a release.
The draft is for review. Tagging and publishing are separate decisions.

Use `tester-guide` to collect results from people. Paste what they report,
with the build they tested, as evidence here. To move the approved build to
the next branch, use `promote-release`.
