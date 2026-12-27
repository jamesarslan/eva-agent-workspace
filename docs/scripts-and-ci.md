# Scripts and CI

**Use it when** a program starts Eva and nobody sits in front of it: a nightly job, a Git hook, GitHub Actions.

```sh
export EVA_ENDPOINT_KEY="$MODEL_KEY"
eva run --server https://models.example.com/v1 --model my-model \
  --output-format json --check "npm test" \
  "Fix the bug that makes the test fail. Leave the test unchanged." > /tmp/result.json
```

The program `eva` is enough: no `eva setup`, no service. A fresh machine knows no model, so the command names one. `--server` takes any OpenAI-compatible address, for example your own [vLLM or llama.cpp](local-models.md). For Gemini, OpenAI, OpenRouter or Anthropic, [add the model](use-a-key-or-a-plan.md) in the step before.

## What you see

The steps go to standard error, one JSON object goes to the file, also when the work fails: then `error` says why. Shortened, 83 seconds with a model on our own graphics card:

```json
{
  "type": "result",
  "answer": "Fixed the bug in `src/cart.js`: `total()` was applying the coupon percentage to `goods + shipping` …",
  "stop_reason": "completed",
  "usage": { "requests": 13, "tokens_in": 50124, "tokens_cached": 25856, "tokens_out": 9866 },
  "refused": [],
  "model": "muse-glimmer-1.5-30b",
  "checks": [ { "passed": true, "exit_code": 0, … } ]
}
```

The exit code says how it ended:

| Code | Meaning |
|---|---|
| `0` | Done. With `--check`, your check passed |
| `3` | The key is missing or was refused (HTTP 401) |
| `4` | Stopped at a limit, for example `--max-steps` |
| `5` | Done without `--check`, but a step was not allowed. `refused` names it |
| `6` | Your check still fails |

`1` and `2` stand [with the rest](commands.md#eva-run).

## In GitHub Actions

```yaml
jobs:
  repair:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v5
      # … put `eva` on the path here
      - run: >
          eva run --server "$MODEL_URL" --model my-model --check "npm test"
          "Fix the bug that makes the test fail. Leave the test unchanged."
        env:
          MODEL_URL: https://models.example.com/v1
          EVA_ENDPOINT_KEY: ${{ secrets.MODEL_KEY }}
      - run: git diff
```

## When it goes differently

**A step was not allowed.** Eva edits and tests in the project by herself. On a new computer she says in a note that commands with code of their own, such as `node -e`, are refused. `--ask smart` lets them run. Installing a new package or pushing still needs a yes, and nobody is there. Let your script do that step before or after her. In a container that you throw away, `EVA_FULL_ACCESS=understood eva run --yolo …` asks nothing.

**"Made room in the conversation" comes again and again.** Eva could not find out how much a server of your own holds and starts carefully. Tell her the number: `--window 65536`.

**The result lands in the project.** Then the model may read it. Write it to another folder, as above.

## Next

- [Every option of `eva run`](commands.md#eva-run)
- [Review before a pull request](review-before-a-pull-request.md)
