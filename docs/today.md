# Today

Open **Today** to see what needs your input, return to a live session or check a result. Nothing starts or gets approved just by looking.

![Today in the local preview with sample requests, two live sessions and a running job](images/today.png)

## Try a sample

From the repository root, run `cargo run -p eva-web --example preview`. Open [Today in the preview](http://127.0.0.1:8787/#/today) and look for **Sample data**. This works without a model, account or project.

1. Choose **Play demo** in **Watch factory** to see how a run moves through its stages.
2. Return to **Today**. Open a question in **Needs you** to see its conversation. Open a waiting run to see its stage.
3. Choose **Proofs** and select a result to inspect the revision and checks. A passing check covers only what it tested.
4. Choose **Reproduce a bug** to try a [worked example](recipes.md). Enter the report and expected outcome, then preview the instructions. Editing an answer clears the old preview. **Review in Runs** opens a draft where supported. Check the folder and worker before starting a real run.

Close the preview with Ctrl+C. Its sample work stays separate from your own.

## Use your own workspace

Run `eva open` with the daemon running. Choose **Today** or press **G**, then **T** outside an editor. The default local address is [http://127.0.0.1:4310/app/#/today](http://127.0.0.1:4310/app/#/today). On a narrow screen, use Today in the bottom bar.

Select **Start here** to open Today first in this browser. Select it again to return to Chat on startup. A bookmark to a specific view still opens that view.

| To do this | Open |
| --- | --- |
| Decide whether to allow an action | **Needs you**. Inspect the request in its original Chat, Work session or run. |
| Answer a question or steer a worker | The matching thread or [Work session](work.md). |
| See what else is running | **Live**. Waiting items appear under **Needs you**. |
| Revisit a finished local run | **Recent**, then the row you want. |
| Check a specific revision | **Proofs**. Open a result to see the evidence before relying on it. |
| Check a scheduled task | **Routines**. Open the [routine](routines.md) to review its schedule and last outcome. |
| Start from notes, a report or a release candidate | **Start a task** or [All templates](templates.md). |

## What the numbers mean

A waiting run may also have an approval card. A chat can contain several questions. Tool approvals appear under the conversation that asked. Follow the links to the source before counting separate decisions.

Today refreshes about every 20 seconds while visible. It reads up to 50 recent Work sessions. Local runs come from the daemon’s health check. If the check failed or is over 90 seconds old, Today marks that source unavailable. Choose **Refresh** to retry. An unavailable source is different from an empty queue.

Proofs and routines load on demand. The summary includes up to 20 recent proof records. Custom routines can be disabled. Work on another computer may be absent from this local view.

In a terminal, run `eva today` for a short summary or `eva today --json` for counts without project names or prompt text. See [the CLI fields](commands.md#eva-today) and [the two read-only API calls](api-newer.md#today).
