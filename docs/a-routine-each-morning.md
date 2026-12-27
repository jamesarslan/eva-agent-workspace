# A routine each morning

**Use it when** you read the same pages every day. Eva reads them before you get up and leaves you five lines.

Eva must run in the background. `eva setup` arranges that. On Linux and Windows, `eva service start` then starts her now. Then say it in one sentence:

```sh
eva routines add --name "Release news" "Every weekday at 7:30, read https://nodejs.org/en/blog/release and https://github.com/astral-sh/uv/releases and tell me in five lines what the newest versions changed and what could break my projects"
```

## What you see

```text
Understood:
  Name:     Release news
  Schedule: Weekdays at 07:30
  Next:     Mon, Dec 28 at 07:30 · Tue, Dec 29 at 07:30 · Wed, Dec 30 at 07:30
  …
Create this routine? [y/N] y
Created routine 'Release news' … — Weekdays at 07:30.
```

Try it now instead of waiting for Monday:

```sh
eva routines run "Release news"
```

After 21 seconds with Gemini 4 Neon:

```text
Routine 'Release news': finished, not checked
1. **Node.js 27.0.0-alpha.0.5.0 (Alpha)** stabilizes `process.execve`, `util.getCallSites`, …
```

The terminal shows the beginning. The whole answer stands on the page: **Settings**, **Routines**, then the routine, then **Read the whole answer**. After a run at its time the computer shows a notice.

Add "If there is nothing new, answer only: Nothing new", and a quiet day sends no notice.

## What a routine is good for

It reads and answers. Good: release notes, prices, a status page, tenders, or calendar and mail when you [give it the app](plugins.md). It cannot work in your project, run commands or change files. For that, start a [Work session](leave-a-long-job.md).

## When it goes differently

**Another time:** `eva routines edit "Release news" --weekdays 8:00`. **A break:** `eva routines disable "Release news"`.

**The computer was off at 7:30.** `eva routines show "Release news"` says what happened and when it runs next. [What happens with a missed time](routines.md).

**A page wants a sign-in.** Set the routine up in a new chat on the page of the computer where Eva runs, and say that the page needs your sign-in. After **Set it up** Eva leads you through it.

## Next

- [Routines in full](routines.md)
- [Everything Eva can connect to](plugins.md)
