# An error, or something is wrong

First, let Eva look:

```sh
eva doctor
```

It goes through the installation and writes behind each fault what helps. Where Eva can repair it herself, the line says so.

## Installing and starting

**`command not found: eva`**
Open a new terminal. If that does not help, the folder with Eva is not in your `PATH`. [Install Eva](getting-started.md#1-install-eva) has the line for it.

**macOS or Windows warns about an unknown program**
Eva is not signed yet. [Getting started](getting-started.md#1-install-eva) shows how to open it on your system.

**`Eva is not running at http://127.0.0.1:4310.`**
The page, routines, Work and agents need Eva in the background. Start her with `eva service start`. When she was never set up here, `eva setup` comes first. `eva` in a folder and `eva run` work without.

**`Eva cannot listen on 127.0.0.1:4310 (Address already in use …)`**
Eva may be running already: look with `eva service status`. If it is another program, end that one, or change `bind` under `[server]` in Eva's `eva.toml`.

**The page asks for a link or a code**
On the computer where Eva runs, `eva open` opens it for you. For another computer or a phone, `eva connect` there makes both.

## The model

**`No running model server was found`**
Eva has no model yet. [Use a key or a plan](use-a-key-or-a-plan.md), or start [one on your graphics card](model-on-your-graphics-card.md).

**`… needs its key: GEMINI_KEY is not set.`**
You told Eva to take the key from that variable, and this terminal does not have it. Set it, or keep the key in the vault instead.

**`Google refused the API key of this model.`** or **`The model server refused the key or the sign-in (HTTP 401).`**
The key is wrong or has ended. Make a new one at the provider. Put it where the old one was: on the page under **Settings**, **Models**, in the variable, or with `eva lanes remove` and `eva lanes add`, and then `eva service restart`.

**`The model server wants a payment first (HTTP 402).`**
The credit at your provider is used up.

**`The model server takes no more requests for now (HTTP 429).`**
A limit of your plan or provider. Eva tries a few times by herself. Wait a little, or take another model: Ctrl+X in `eva`, `--lane` with `eva run`.

**`The model server does not know this address or model (HTTP 404).`**
Look at the spelling of the model: `eva lanes` shows what is set up.

**`The model server has a problem of its own (HTTP 500).`**
With a model at home the memory is often full. Look into the window or the log of the server.

**"Made room in the conversation" comes again and again**
Eva thinks that the model holds less than it does. Tell her: `eva run --window 65536 …`. For a chat on the page, open **Agents** through **Search**, then **Edit** and **Models**. Choose a certain model of Eva Native there, and the field **Working context in tokens** appears.

## While Eva works

**`Not allowed in this run: …`**
`eva run` met a step that needs a yes, and nobody could give it. Start `eva` instead and answer, or see [Scripts and CI](scripts-and-ci.md).

**`The check still fails.`**
Eva tried, and your check is still red. Her changes are there: look with `git diff`. Say more in the task, or allow more tries with `--check-rounds 5`.

**She asks too often**
Type `/mode smart` in the terminal, or choose **Smart** beside the message box on the page: then she asks only before risky steps. She asks before every single step? Then the computer is at Safe, and `eva level balanced` changes that. [Why Eva asks](why-she-asks.md)

**You want to stop her**
Esc in the terminal, **Stop** on the page. Work that runs in the background: `eva work` lists it, and `eva work stop ID` stops it.

**She changed something you did not want**
`eva -c`, then `/undo`. On the page, **Undo** stands under the answer.

**`The piped text is longer than 2 MB.`**
Save it as a file and name it: `eva run --file big.log "…"`.

## Still stuck?

Ask Eva in a new chat on the page, or with `eva chat --agent eva`: "What is wrong with …?" There she can check herself. Or [open an issue](https://github.com/jamesarslan/eva-agent-workspace/issues) with the output of `eva doctor`. Read it first, because it names folders of your computer.

## Next

- [Update, back up, remove](maintenance.md)
- [Getting started](getting-started.md)
