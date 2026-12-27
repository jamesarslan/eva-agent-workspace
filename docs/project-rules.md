# Rules, commands and skills of your project

Tell Eva once how your project works. The files lie in the repository, so your team has them too, and other agents can read them.

## Rules: `AGENTS.md`

Type `/init` in the project. Eva looks around, tries the commands and writes the file. In our small shop that took 33 seconds. Or write it yourself:

```markdown
# demo-repo

- All amounts are whole cents. Never use a decimal number for money.
- Run `npm test` after each change.
- No new dependency without asking.
```

Eva reads it at the start. `AGENTS.md` then stands under her name:

```text
   AGENTS.md · 7 skills
```

Short is good: it goes along with every question, and Eva cuts a very long one. A folder inside the project can have its own `AGENTS.md`. Eva reads it when she works there. Is there only a `CLAUDE.md`, she takes that.

## A command of your own

A text that you type again and again becomes a file in `.eva/commands`. This is `.eva/commands/changelog.md`:

```markdown
---
description: Write the changelog since a commit
---
Write the changelog since $1 from the Git log. One line for each change, in the words of a user.
```

Now `/changelog v1.2.0` works, and `/ch` shows it in the list. The first time Eva shows the text and asks whether to send it. Files in `.claude/commands` work the same way.

## A skill

A command starts when you type it. A skill is opened by Eva herself, when the work fits its description. This is `.eva/skills/release/SKILL.md`:

```markdown
---
name: release
description: How this project is released. Use it when somebody asks for a release or a version number.
---
1. Run `npm test`.
2. Raise the version in `package.json`.
3. Write the changelog.
```

We asked "How do I store a price of 4.90 here, and what happens before a release?", and the first step was:

```text
✓ Opened the skill release
```

`/skills` shows all of them, after `/reload` also a new one. Skills in `.agents/skills` and `.claude/skills` count too. Skills that lie in a project count in the terminal, with `eva` and `eva run`.

## Next

- [Notes that Eva keeps for you](memory.md)
- [Commands of your own in full](commands.md#commands-of-your-own)
