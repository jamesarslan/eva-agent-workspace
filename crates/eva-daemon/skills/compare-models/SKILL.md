---
name: compare-models
description: Compare a local model, subscription or API on the same task while keeping routing, costs and outcomes clear.
license: MITNC-1.0
---

Fix the task, folder contents and acceptance check before switching models. Use a disposable fixture with no real connection data. Record the provider, exact model ID, effort and harness that actually answered. Keep missing or substituted models out of the results.

Use paired runs when possible. Count failures and timeouts in the denominator. Report elapsed time and correctness separately. Mark unavailable cost or usage as unknown. Compare paid routes only when the user has authorized them. Stop if a requested model cannot be identified.
