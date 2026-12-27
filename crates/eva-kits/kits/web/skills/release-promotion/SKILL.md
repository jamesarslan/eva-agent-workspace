---
name: release-promotion
description: "Promote a release to the next environment, such as staging to production: compare, choose the rule, stop for the owner's go, promote the tested build and check the running version."
license: MIT
metadata:
  source: eva
  version: "0.5.0"
---

## When to use

- You are asked to prepare, promote or ship a release from one environment to the next.
- You are asked what is ready to release, what is held back, or what blocks the next step.

This text cannot enforce an approval. The stop points work only because you stop at them. A push, a tag and a deployment each reach other people: do one only after the owner said go for that exact revision and target.

## Words

- Lower: the environment the release comes from, for example `staging`.
- Target: the environment it goes to, for example `production`.
- Candidate: one full commit hash. A branch name moves, a hash does not.

## Steps

1. Pin the candidate. Fetch only when the owner allows network access, then read:

   ```
   git rev-parse --verify --end-of-options "<candidate>^{commit}"
   git --no-pager log --oneline <target>..<candidate>
   git --no-pager log --oneline <candidate>..<target>
   ```

   The second command shows what the target will get. The third shows what the target has and the candidate lacks. Name every change that was not reviewed. For several projects, do this for each one before anything moves.
2. Choose the rule.

   | What you see | Rule |
   | --- | --- |
   | `git merge-base --is-ancestor <target> <candidate>` exits 0 and everything in the range may ship | Fast-forward |
   | The lower branch also holds work that must not ship | Cherry-pick the approved commits to the target, then port them back to the lower branch |
   | The target has commits the candidate lacks | Port those back first. Do not overwrite them |
   | Production starts from a version tag | Tag the tested revision. No branch moves |

3. Wait for the lower environment. Its build for this exact hash must be finished and its required checks must have passed. A result from another hash does not count. Promoting while the build still runs is a known way to ship the wrong image.
4. Use the same build. Promote the image or package that was tested, by its ID or digest. Do not rebuild. If this hash has no build, stop: a commit made directly on the target branch often has none. A cherry-pick is a new hash and needs its own build and checks.
5. Write the package before asking:

   ```
   Order  Project    Revision  Rule          Checks        Rollback target
   1      demo-api   1a2b3c4   fast-forward  unit, smoke   9f8e7d6
   2      demo-web   5d6e7f8   fast-forward  unit, smoke   0c1b2a3
   Held:  <item and why>
   Data steps: <each step, its dry-run result, how to undo it>
   Open questions: <what the owner must decide>
   ```

   The rollback target is what runs in the target environment now. Look it up, do not guess.
6. STOP. Ask the owner to say go for this package. Write down who said it, the words, the revision, the target and the scope. The go ends when the revision, target or rule changes. "Looks good" about a test result is not a go for production.
7. Promote one row at a time, in order. Ask before each push, tag or deployment, even after the go. Stop at the first row that fails. Do not start the next one.
8. Check the running version. Read the revision or version that the target itself reports, then run the smoke checks. A green pipeline only says that the pipeline ran.
   - It reports the approved revision and the checks pass: the row is verified.
   - Anything else: STOP. Show the rollback target and the exact command, and let the owner decide.
9. Close. Confirm that cherry-picked commits were ported back, list what is still held, and say who must be told.

## Never without an explicit request

- Force-push, delete or move an existing tag, or rewrite a release branch.
- Skip a required check, or call a skipped check a pass.
- Run a data step in the target without a dry run and a way back.
- Release more than the package lists because it is "already in the branch".

## Report

```
Done:            <rows verified, with revision and what the running version said>
Left:            <rows not started, held items and why>
Waiting for you: <the one decision you need>
Next:            <the next safe step>
```

## Gotchas

- `git log` on a local branch shows what was last fetched. Say when that was, or fetch when allowed.
- A pull request that was merged with squash has a new hash. Compare content with `git --no-pager diff <a> <b>`, not only hashes.
- With fast-forward the lower and target branches end at the same hash. A go for staging is still not a go for production.
- Logs and build pages can hold tokens. Quote single lines, never whole sections.
