# Run a reviewed list of factory tasks

Use a list for two to ten independent tasks on one local factory. Eva runs one task at a time. A question, failed check, missing result or changed permission stops the list. There is no timer, inbox watcher or automatic retry.

## Try it without running a worker

In the seeded web preview, open **Build → Factories → demo-app → Tasks and runs → Run a list**. Select **Start practice**, then **Finish sample task**. Choose **Stop after current** and finish the active sample to see which tasks get skipped. Practice uses local example data and changes no project files.

For a separate example of a team handoff, open **Watch factory → Play example**. Select a message or scrub the timeline to see why a step is waiting. The example runs entirely in the browser.

## Set up a new local factory

Only choose **Autonomous** for a folder and worker you trust to edit files without asking. On a computer already at **Turbo**, choose **Everything** in Settings to show the full setup.

1. Select **Build → Factories → New factory**. Choose the folder, describe the goal and enter a check that fails if the project breaks. Name the worker profile if you need a specific agent.
2. Select **Autonomous** under **Approval level**. The suggested limits are 20 minutes per run, one run at a time and five runs per day. Edit all three to suit this project. A task list always runs in sequence.
3. Choose **Review setup** and check the folder, worker, command and limits. If you trust the folder, tick the box, type the factory name exactly and select **Confirm and save**. This runs the baseline checks.
4. Choose **Prepare a list** to open an empty draft. No task starts until you review the list and choose **Start**.

### Choose a saved OMP preset

When this computer has a compatible OMP installation and saved presets, **OMP presets** appears beside **Worker profile**. Pick a name to fill in `omp-preset:<name>`. Capitalization matters. Confirm the exact preset when you approve setup. OMP keeps its own permission checks and a request for approval can pause the list.

The picker only shows names from the local OMP configuration. Shared model accounts and Work defaults do not select a factory worker. To use another worker, edit **Worker profile**. Leave `auto` to let Eva choose.

To check a preset in a terminal, run `wb doctor --profile omp-preset:studio --read-only`, replacing `studio` with its exact name. For a test run, use a disposable Git project with its own checks.

```sh
wb run "Update the sample heading" --profile omp-preset:studio --workflow direct --verify-cmd "cargo test"
```

With a saved preset, Workbench refuses a separate model override. If the preset is renamed, missing or ambiguous, the run stops. A provider limit will not make Workbench select the next worker. OMP still controls its own roles, tools, retry settings and billing. Review them before starting. Pinning the name does not freeze the contents of the preset.

Older multi-provider profiles such as `omp-gemini` still allow fallback. Their Codex preset slot now looks for `openai-codex`. To keep an older custom preset, choose it by name. The old `omp-yolo` alias behaves like `omp` and honors OMP’s own approval settings.

## Start a real list

1. Open **Build → Factories** and check **Setup** on the local factory. Read the folder, worker, checks, delivery settings and limits.
2. Open **Tasks and runs → Run a list**. Enter one task per line. For example, label the search field on one line and test the empty state of the reports page on the next.
3. Choose **Review list**. Check each task and the destination together, then select **Start 2 tasks** for a two-task list.

**A real task can change files and use provider credits.** Each task uses the factory’s normal worker and delivery rules. A factory with merge delivery may merge each verified task into its approved target. Even then, later Git tasks can start from the original commit without earlier changes. Outside Git, workers may change files in place. Use **One task** when the next change depends on accepting the previous one.

A list requires an existing **Autonomous** factory on a computer already at **Turbo**, with explicit baseline evidence and trusted checks for that exact folder. All three limits must be set. There must be room for the whole list under today’s UTC run limit. These limits govern run counts and timeouts. They do not cap spending. If you use Guarded or Assisted, stay in **One task** to review each launch. The list cannot increase access or approve a waiting worker.

## Watch a list

Select **Watch list** on the task panel, or open **Watch factory → Automation** and choose the factory under **Task lists**. **Sessions** returns to project activity. **Play example** opens a separate simulation.

- Switch between **Map** and **Studio** to see the same ordered tasks. A waiting task follows its predecessor only after verification. Select a step to inspect it, then use **Follow current** to rejoin the list. Arrow keys move between steps. Enter selects one.
- While a task runs, Watch shows the configured worker when known. A confirmed result adds the actual worker and elapsed time when available. **Verified** counts tasks with matching Workbench results and successful checks. A question or approval records what stopped the list. Use **Open run** to check whether the worker still needs you.
- **Stage map** shows the stages of that specific run. Use the browser’s Back button to return. You can also inspect individual live jobs under **Staged runs**. **Factory plans** shows the saved recipe.
- **Manage in Build** reopens the same list. Both addresses include the factory name and list ID and survive a page reload. If a new list replaces it, choose the new list explicitly.

## Stop or recover

- Keep Eva running on the host computer. You can close the browser. Reopen **Tasks and runs → Run a list** on the same factory and use **Refresh** to check the latest state.
- **Stop after current** lets the active task finish and skips the remaining tasks. It leaves the worker’s existing changes in place. If no task has started yet, the list stops before the next dispatch.
- **View run** in Build opens the same record as **Open run** in Watch. The foreground worker must return before either link can appear. If a result is missing, check **Runs** before retrying.
- If a task needs input or a safety decision, inspect the run. Finishing that review does not restart the list. Check the branches and results before submitting only the remaining work. If the result is uncertain, check **Runs** first.
- The daemon holds the latest list for each local factory in memory. Restarting it drops the list and never launches the remaining tasks. Already started commands have separate factory records and may still need attention. Check for an active worker before trying again.

## Local API

Authenticated owners can use `GET` and `POST /api/local/factories/{name}/batch` on this computer. The local factory list advertises `batch_supported: true` and, when available, `batch` with `id`, `status`, `current` (one-based or zero when idle), `completed` and `total`. Remote entries omit the capability.

A GET checks the current factory and returns `recipe_revision`, `batch_revision`, `work_level`, `can_start`, `reason`, `max_tasks`, `max_task_chars`, `remaining_today` and the latest `batch` or `null`. Eligible responses also carry the reviewed `folder`, `worker`, `limits` and `deliver`. The two revisions bind a review to this daemon, recipe, permissions, check evidence, history and previous list. Refresh and review any change before submitting.

POST the exact ordered tasks after confirmation. Each must be distinct after trimming, nonempty, free of credentials and protected placeholders, at most 4,000 characters, and cannot start with a hyphen.

```json
{
  "action": "start",
  "confirm": true,
  "expected_recipe_revision": "<recipe_revision from GET>",
  "expected_batch_revision": "<batch_revision from GET>",
  "tasks": ["Label the search field", "Test the empty state in Reports"]
}
```

A `202` response confirms acceptance. Poll GET for the result. To stop the identified list, POST `{"action":"stop","id":"<batch.id>"}`. The response is `200` with the current status. A stale review, competing web launch on the same folder or mismatched stop ID returns `409`. If a response is lost, read the status before deciding what to do.

List states are `running`, `stopping`, `completed`, `stopped`, `blocked` and `failed`. The optional `batch.worker` records the configured profile at launch, which can be `auto`. Each item carries `task`, `status`, `message` and, when available, timestamps and a verified Workbench `run_id`. Item states are `pending`, `running`, `completed`, `blocked`, `failed` and `skipped`. A blocked item without a start time never launched.

A matching Workbench receipt can add the resolved `worker` to a task, plus `request` with value `input` or `approval` when the task stopped for a person. These describe the result when the list stopped. Opening the run retrieves its current state. No raw worker output, question text or checkpoint is included.

Eva repeats the policy and ledger checks for every launch. The normal factory reservation still enforces active and daily limits across the CLI and web. A list uses foreground `wb run --json` and a fresh `wb status` lookup for each result. A zero exit code alone cannot advance it. The matching checkpoint must confirm the task, folder, worker, safety, successful configured checks, permitted delivery and any requested proof or reviews. A factory ledger ID tracks the command separately and cannot substitute for a Workbench run ID.
