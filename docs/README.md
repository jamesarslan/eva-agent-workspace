<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../brand/eva-mark-light.svg">
    <source media="(prefers-color-scheme: light)" srcset="../brand/eva-mark.svg">
    <img alt="Eva" src="../brand/eva-mark.svg" width="48">
  </picture>
</p>

# Eva documentation

Every page of `docs/` is listed here. For Eva in two minutes, see the [front page](../README.md).

## Start

- [Getting started](getting-started.md): install Eva on Windows, a Mac or Linux.
- [First steps](first-steps.md): from the installed program over the page in the browser to a first repaired bug.
- [Choose your tools](batteries.md) with examples for each battery, setup requirements and privacy notes.
- [Coming from another agent](coming-from-another-agent.md): you know Claude Code, Codex, OMP, Pi or Goose.
- [Use Eva from another agent](use-eva-from-another-agent.md): let Claude Code, Codex and others set Eva up and hand her a task.
- [An error, or something is wrong](trouble.md): what you see, why, and what to type.
- [Updates, backups and trouble](maintenance.md): a new version, going back, moving to another computer, removing her.

## Guides

- [Repair a failing test](repair-a-failing-test.md): Eva works until your own test passes.
- [Understand a project](understand-a-project.md): what it does, how to build it, where to start reading.
- [Change many files, and look before you keep it](change-many-files.md): a plan first, then the change, and a way back.
- [Review before a pull request](review-before-a-pull-request.md): real faults with file and line.
- [A model on your own graphics card](model-on-your-graphics-card.md): for 16 GB and for 32 GB.
- [Use a key or a plan](use-a-key-or-a-plan.md): Gemini, OpenAI, OpenRouter, Anthropic or ChatGPT.
- [Scripts and CI](scripts-and-ci.md): one command, a JSON answer and an exit code.
- [Leave a long job running](leave-a-long-job.md): close the window, and the work goes on.
- [Work on another computer](work-on-another-computer.md): over SSH, from the computer in front of you.
- [Answer from your phone](answer-from-your-phone.md): in its browser, without an app.
- [A routine each morning](a-routine-each-morning.md): Eva reads, and the summary waits for you.
- [Coming from another agent](coming-from-another-agent.md): the same things under Eva's names.

## Everyday use

- [In the terminal](everyday.md): stop, undo, go on with yesterday's chat, and leave.
- [The page in your browser](the-page.md): where everything is, and how to find it.
  - [Today](today.md): what waits for you, what runs and what is done.
  - [Projects](projects.md): the folders that chats belong to.
- [Rules, commands and skills of your project](project-rules.md): what Eva reads by herself.
  - [Memory](memory.md): notes that Eva keeps for a folder or for you.
  - [Templates](templates.md): saved requests, and how to change them.
  - [Three recipes](recipes.md): meeting notes, a bug report and a release decision.
- [Connect an app](connect-an-app.md): mail, calendar, issues, and what each may do.
  - [Web reading and search](web-reading.md): how Eva reads pages, and who gets the words of a search.
  - [Messages](messaging.md): Telegram and WhatsApp Business.
- [An agent of your own](your-own-agents.md): one for each kind of work.
- [Voice](voice.md): speak to Eva.
- [Bring chats along](bringing-chats-along.md): chats of ChatGPT, Claude and other agent programs.
- [Words that Eva uses](words.md): lane, judge, mode, level, Work and more, in one sentence each.
- [Settings guide](guide.md): ask Eva to change how she looks and starts, in English or Swedish.

## Models

- [A model on your own graphics card](model-on-your-graphics-card.md): the short way.
- [Use a key or a plan](use-a-key-or-a-plan.md): the short way.
- [What it costs](cost.md): where you see it, and where you can set a limit.
- [Local models](local-models.md): connect a model server, or download a model and run it.
  - [Recommended local model](recommended-local-model.md): a fine-tune by Eva’s author, for 16 GB of graphics memory or more.
  - [Packs](packs.md): ready-made setups, with their download sizes.
- [Sign in](agent-sign-ins.md) with `/login`, `eva login` or **Models**. See which plan, key or program works where.
- [More coding agents](more-coding-agents.md) — GitHub Copilot, Grok Build, Cursor, Kimi Code, Qwen Code, OpenCode, Goose and Gemini CLI, plus named profiles for Codex, Claude Code, OMP, Pi, Antigravity and FreeHand.
  - [Agent setup](agent-setup.md): install and connect the other agent programs that Eva works with.
- [Model connections](model-connections.md): add an API account, find a model, and take your setup to another computer.

## Computers

- [Work on another computer](work-on-another-computer.md): the short way.
- [Answer from your phone](answer-from-your-phone.md): the short way.
- [Computers](machines.md): add another computer over SSH and see what runs there.
- [Work on your other computers](other-computers.md): start, follow and stop work there.
- [Eva on a server](server.md): use it from your laptop or your phone.
  - [Hosting](hosting.md): Docker, a rented server or a cloud service.
- [iPhone app](phone.md): pair the app that is in private testing.

## Safety

- [Why she asks, and the mode that asks less](why-she-asks.md): Smart, full access, and one tool for good.
  - [Safety](safety.md): what Eva does by herself, what she asks, and what no level can promise.
  - [Agent permissions](agent-permissions.md) compares approval modes, tools and handoffs across six agents.
- [Privacy and security](privacy-and-security.md): where your data lies and what leaves the computer.
- [How well does Eva solve?](results.md): what we measured, how, and what it does not show.

## Reference

- [Commands](commands.md): every `eva` command, with `eva run --check` and all keys of a conversation.
- [Web interface](web.md): every page, on a large screen and on a phone.
- [Work sessions](work.md): longer work in a project, with goals, helpers, approvals and copies.
- [Models and lanes](models-and-lanes.md): the order of your models, backups and the settings behind them.
- [Plugins](plugins.md): connect apps and services, and say what each may do.
- [Agent workspaces](agent-workspaces.md): specialists with a folder, skills, a browser and a memory of their own.
- [Routines](routines.md): saved requests on a schedule or after a run.
- [Setup and service](setup-and-service.md): what `eva setup` does, trying Eva without installing her, starting with your computer, and removing her.
- [Who does the work](who-does-the-work.md): which program does a coding run.
- [Task lists](factory-batches.md): several tasks one after the other in a code factory.
- [What writes down your speech](voice-engines.md): the engine behind the microphone.

### For contributors

- [Architecture](architecture.md): how the parts work together, all crates and folders, and how changes are checked.
- [Measuring the harness](measuring.md): run `eva-evals`, compare two runs, and compare Eva with other agents.
- [Feature parity](parity.md): each ability with the tests that show it. A test reads this page.
- [Newer daemon API routes](api-newer.md): routes and feature flags for apps.
- [Chat stream contract](stream-contract.md): the events of the streamed chat route. A test reads this page.
- [Release bundles](release-bundles.md): build and check the archives, setup files and packages.
- [Checking Eva on Windows](windows-validation.md): what runs by itself there, and what to check by hand.
- [Brand and logo](brand.md): files, colours and rules.
