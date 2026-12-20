---
name: eva-workspace-audit
description: Audit or redesign Eva model selection, agent setup and tool access across Chat, Work and the CLI. Use for workspace workflow changes or regressions involving project defaults, live sessions or setup transfer.
---

Start from the user’s goal in a folder. Describe the fewest decisions needed, then trace the actual UI or CLI choice through the daemon to the selected agent. Compare the observed behavior with a simpler design. Keep features that solve a demonstrated need. Avoid inferring intent from a previous implementation.

Use the repository’s AGENTS.md test isolation rules. For OMP settings, also point WB_OMP_CONFIG, HOME and USERPROFILE at disposable storage. Use fake agents, a loopback service or the preview fixtures.

Choose the checks that exercise the change.

- Pick the second of two similar models. Check the full provider/model ID and effort at the agent boundary, including OpenRouter IDs with multiple slashes. Preserve named role maps.
- Change a session model with an unsent draft. Return to a different project and verify its account, draft, tools and trust. Reopen the first project and distinguish resume from a fresh start.
- Check empty setup, missing agents, stale choices, unsupported tool access and revoked permissions. A displayed choice should reflect what the agent actually receives.
- Preview a setup package on a second home. Verify unchanged conflicts, reconnection prompts and a second import. Keep credentials, permissions and executable configuration local.
- Test keyboard input and a narrow phone viewport. Measure the steps and requests before and after if claiming a speed improvement.

Report what ran against a real agent, a fixture or a browser. Identify any remaining untested path.
