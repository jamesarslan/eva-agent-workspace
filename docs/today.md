# Today

Open **Today** to see what needs your input, return to a live session or check a result. Nothing starts or gets approved just by looking.

![Today in the local preview with sample requests, two live sessions and a running job](images/today.png)

## Try a sample

From the repository root, run `cargo run -p eva-web --example preview`. Open [Today in the preview](http://127.0.0.1:8787/#/today) and look for **Sample data**. This works without a model, account or project.

1. Choose **Play an example** to see how a run moves through its stages.
2. Return to **Today**. Open a question in **Needs you** to see its conversation. Select a run in **Waiting** to inspect a run’s stage and current status.
3. Choose **Proofs** and select a result to inspect the revision and checks. A passing check covers only what it tested.
4. Choose **Reproduce a bug** to try a [worked example](recipes.md). Enter the report and expected outcome, then preview the instructions. Editing an answer clears the old preview. **Review in Runs** opens a draft where supported. Check the folder and worker before starting a real run.

Close the preview with Ctrl+C. Its sample work stays separate from your own.

## Use your own workspace

Run `eva open` with the daemon running. Search for **Today**, or press **G**, then **T** outside an editor. The default local address is [http://127.0.0.1:4310/app/#/today](http://127.0.0.1:4310/app/#/today).

Select **Open Eva on this page** to open Today first in this browser. Select it again to return to Chat on startup. A bookmark to a specific view still opens that view.

| To do this | Open |
| --- | --- |
| Decide whether to allow an action | **Needs you**. Inspect the request in its original Chat, Work session or run. |
| Answer a question or steer a worker | The matching thread or [Work session](work.md). |
| Check a queued or paused run | **Waiting**. Open the run to see why it stopped or what comes next. |
| Pick up open work | **What is left**. See the finished and open tasks of a session before you return to it. |
| See what else is running | **Live**. An idle session is still open. |
| Revisit a finished local run | **Recent** marks how many local runs failed or were held back. Choose a row to inspect it. |
| Check a specific revision | **Proofs**. Open a result to see the evidence before relying on it. |
| Check a scheduled task | **Routines**. Open the [routine](routines.md) to review its schedule and last outcome. |
| Start from notes, a report or a release candidate | **Start a task** or [All templates](templates.md). |

## What is left

This card lists up to six open sessions that reported tasks or wait for you. Each one shows what is done, what is left, what waits for you and what to do next. Eva builds it from saved facts and does not ask a model. A session without a task list or an open request is not listed here. See [Work](work.md#see-what-is-left).

## What the numbers mean

**Needs you** groups questions and approvals by where you can act. **Review** opens the request in its original context. **Answer** takes you to the question. A run can have an approval card too, so counting rows can count the same decision twice.

**Waiting** shows queued and paused runs. If an older computer only reports that a run is waiting, look here and open the run to check who needs to act. On computers that report the queue separately, `eva today` also counts queued runs as waiting. Older computers can report queued runs as running.

**Asked** shows the oldest known open request in a Work session. **Updated** shows the last recorded change to a session or run. The worker name appears when known. A long gap alone cannot tell you whether work has stalled. **Recent** lists the latest recorded updates first.

Today refreshes about every 20 seconds while visible. It reads up to 50 recent Work sessions. Local runs come from the daemon’s health check. If the check failed or is over 90 seconds old, Today marks that source unavailable. Choose **Refresh** to retry. An unavailable source is different from an empty queue.

Proofs and routines load on demand. The summary includes up to 20 recent proof records. Custom routines can be disabled. Work on another computer may be absent from this local view.

In a terminal, run `eva today` for a short summary or `eva today --json` for counts without project names or prompt text. See [the CLI fields](commands.md#eva-today) and [the two read-only API calls](api-newer.md#today).
