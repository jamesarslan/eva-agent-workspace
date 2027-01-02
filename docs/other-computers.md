# Work on your other computers

When another computer of yours has its own Eva, you can start and steer agents there from this one: on the page, or by asking Eva in Chat and in Work. First [add it](machines.md#adding-a-computer). Once a check has reached it, Eva finds the one there by herself; see [Computers](machines.md#another-eva-on-a-saved-computer). Both Evas need a version that has this. An older one says that it cannot do it yet.

## Name a computer in a message

Write the name of a computer in a message, and the agent knows which one you mean. A chip above the text shows it, and its **×** takes it back. Each computer can have up to three nicknames: choose **Name and nicknames** in the menu of its card under **Computers**. No two computers share one.

- **Counts at once:** `@studio`, and a name with a space, a hyphen or a digit, such as `gpu-box`.
- **Counts when it fits:** a name that is a plain word. For "studio" the model hears that you may mean the computer, and decides by the rest of your message. The page shows **studio?**. After a press it counts for sure, and **Always** makes it so from then on. In `eva chat`, Tab behind the word does it.
- **Left alone:** names in code, quotes, paths, web and e-mail addresses, and in text that you paste. In a terminal that holds for long pasted text.

The message keeps a link to the computer. Only the model reads more: one line with its names, its programs and projects. The names of projects go there in quotation marks, as names and not as instructions. A name gives an agent no rights. When it may not or cannot reach the computer, the chip says so before you send.

## Ask Eva

Ask in your own words:

- "What is running on gpu-box?"
- "Let an agent there list the files in demo-repo and tell me."
- "What did I do there yesterday?"
- "Stop it."

When you name no computer, she looks which ones there are. She looks without asking you, also with a command that only looks. Before she starts, writes to, or stops an agent there, or runs another command, you get the usual card with everything that would be sent. It names the program and the project or folder there that Eva found for your words, or the session that a message goes to and the question that it answers. With **Allow everything**, only the groups that you left ticked ask. With **Plan first** she only looks. A step that the agent there may not take on its own waits for **you**. Eva can answer its questions, and never says yes to such a step.

An answer that takes longer than the turn comes into the same chat later, once, and starts with "Result of the session on gpu-box". Eva looks for it every 20 seconds, after ten minutes every two minutes, and for at most a day. She looks only while a chat waits for something, also when no page is open. When the agent there waits for you, the chat says that too. A Work session gets no such messages; the agent in it reads the result itself. Only for a [Persistent](work.md#persistent) goal that has nothing else left to do, Eva looks in the same way and goes on with the goal when the agent there is done or waits for somebody.

Eva gives these tools only to agents on **Eva Native**, and only in chats and Work sessions that you write in yourself: not in a routine, not in a message from your phone, not for another person and not in a session that another Eva started. A chat that runs on OMP, Codex or Claude Code does not have them.

### Which agent may do it

In **Agents**, choose **Edit** on an agent, then **Workspace**. **Other computers** has three choices:

| Choice | What the agent may do |
|---|---|
| Off | Nothing. It does not hear about your computers. |
| Look only | See what runs there and read sessions. |
| Look and work | Also start, steer and stop agents there, and run single commands. |

Eva herself starts with **Look and work**, so she can work on a saved computer from the start. To turn that off, choose **Agents → Edit** on Eva, then **Workspace → Other computers → Off**. Every other agent starts with **Off**.

**Allow everything** in a chat here counts only here. The Eva on the other computer judges each step again with her own settings, and her question comes to you, also when this chat asks about nothing. The agent here cannot answer it for you. Only when you said yes on both computers to [working freely](safety.md#working-freely-on-another-computer), most of these questions are left out.

## On the page

Choose the computer icon beside **New chat** and pick the computer with your files. After sending a message, open the same title under that computer on another paired desktop or sign in to that computer’s Eva on your phone. The computer keeps a single conversation. Local chats on different installations remain private to those installations.

![The computer button beside New chat opens the list of paired computers](images/pick-host.png)

Check the computer name below the message before sending. With a project selected you can ask questions, dictate a task or review changes here.

![A paired conversation with the project, approval setting, computer name and microphone visible](images/paired-compose.png)

If you started without a folder, choose **Choose project** in the idle chat and confirm with **Use project**. You keep the previous messages. The computer checks that the conversation and folder have not changed before accepting your next request. If another device got there first, read the update before sending again. Older versions can require choosing the folder on the host.

On supported Eva Native chats, open the shield and choose **Plan first** to ask for a read-only turn. The usual mode still asks before remote changes. Choosing a computer never grants extra access.

- **The plus** at a computer in the [side bar](web.md#all-computers-in-the-side-bar) starts a **Chat** with an agent there. Before the first message, Eva shows the projects of that computer with their folders (preselecting that agent's usual project, or **No project**) and says whether the agent can change files there after your yes, only look, or cannot edit in a sandboxed project. An Eva 0.27.0 there chooses the folder itself until updated. The agent works with the settings, accounts and models of that computer, and a step that needs a yes asks you here. [Every change is such a step](safety.md#a-message-from-another-computer-of-yours), whatever the mode of that Eva. In such a chat it has no way to further computers. This needs Eva 0.27.0 or newer there.
- **Separate Work session** starts a session with its own history. Choose the project, the agent and write the message. For Eva Native, **Model** lists the models that are switched on there. A model on a server of your own has the name of that server behind it, such as "Muse Glimmer (gpu-box)".
- A chat or a session opens in the middle of the page, with its project in the head line when known. It shows what was said and done. While the agent works, the button in the message box stops it. A session also takes a message meanwhile, and **End session** ends it for good. A step that needs a yes and a question of the agent appear with their buttons. A step shows all that it would run or change, its folder and the reason. A long one starts with its first lines, and **Show all** opens the rest. When something of it cannot be shown here, because it has more than 100,000 characters or hidden characters, only **Deny** is there. Allow such a step in its session on that computer. A question for a password or a key is answered only at that computer.
- A question can be answered at both computers. The first answer counts, and the second one hears that.
- A chat can be open on both computers. What you write at one of them appears at the other within ten seconds, or as soon as you come back to its window.
- When there is no answer to your message, it stays in the box. Eva looks in the chat there whether it arrived, and says so. She never sends it again by herself.
- **Find an earlier session…** in the menu of the computer shows the text of an earlier one, of any program. When its program can go on with it, a message does that.

### Choose a model on another computer

Open **+** beside the computer that should do the work. In Chat, press the model name in the message box. Search the models and accounts enabled on **that computer**, choose one and set the effort if the model offers it. You can also pick a model when you start a supported Eva Native work session. An existing work session keeps its model.

The computer running the agent uses its own sign-ins and API keys. Only choices and labels travel back to the menu. To use a model server on a third computer, configure it on the computer running the agent first. You can then keep the project on one machine and run the model on another.

In an existing chat, check whether you want the new model to see the earlier messages before you switch. If the selected model disappears or the other Eva restarts, refresh the list and choose again. Your draft stays in the box. If the other Eva is too old to offer a list in Chat, it uses its usual model until you update it.

## Which agents

| Program there | From here |
|---|---|
| Eva Native, OMP | Start, write, stop. Its steps are asked about here. |
| Claude Code, Codex, FreeHand | Start, write, stop. Each keeps its own questions, and Eva never passes a flag that skips them. |
| Hermes, Pi, Antigravity | Only seen. |

An agent works in a project of the other Eva or in a folder under the home folder there. A project goes by its whole name. When two have the same name, Eva adds the folder of each, such as `demo-repo (~/old/demo-repo)`, and asks which one you mean. Everything else with a slash in it is a folder. A folder where an agent started once is a project of that Eva from then on. Hidden folders and projects that are hidden there are not offered, and neither is a folder inside such a project. Eva Native does not work in a project that [works only in the sandbox](work.md#the-project-sandbox), or in a folder inside one. Eva says so before she asks you for a yes, and names the other programs there. When that computer has no sandbox at all, no agent can work in such a project, and Eva says that instead.

## Single commands

The computer that runs a command judges it, because only its Eva knows its projects, home folder and own files:

1. A command that only looks, such as listing files, runs without a question, except in **Ask for everything**. Every other command asks here.
2. A command that changes something outside a project, deletes, sends or installs comes back with its reason. You get a card for exactly this command, and your yes counts once. When this computer would ask too, the one card has the reasons of both and your yes counts at both. Only a command with a real password or key in it can ask twice: it goes there only after your first yes. If you take longer than five minutes, the other computer is asked again, and you are only when its reasons changed.
3. Wiping a disk or a home folder, and changing Eva's own safety level or keys, is refused. No yes changes that.

A command runs in the project that was named, or else in the home folder, where nothing counts as part of a project. It ends after 35 seconds at the latest. Projects that work only in the sandbox take no single commands. For anything longer, start an agent.

## When the connection breaks

A request that starts something carries a number of its own. When the answer gets lost, Eva asks again with the same number, and the other computer does it only once. If that fails too, she says: "It may have been done all the same. Look again before you repeat it."

## Windows

Choose **+** beside the Windows computer and then **Separate Work session**. Pick a visible project or enter a folder under your home folder, such as `projects\demo-repo`. Eva can start, read, continue, interrupt and end sessions there. The programs, models and projects come from Windows.

For a single command, ask Eva Native to run a Windows PowerShell command such as `Get-Location` in the project. PowerShell starts without a profile or an interactive prompt. Both computers check the command. A command that Eva cannot fully check can still require approval, including a write outside a project when either approval group remains on. A project that requires an OS sandbox stays unavailable when the computer has no supported sandbox.

The local `eva` command reached over SSH talks to the Windows service through a separate named pipe. Only the owner on that computer can open it. Eva checks which process connected and rejects programs started by agents. A browser sign-in alone cannot use that pipe.

If only Chat is available, update both Eva and its command on Windows, check that `server.local_socket` is enabled and restart the service. An installation configured with an email allowlist for Cloudflare Access keeps this local channel off. Refresh the computer under **Computers**. **Open its Eva** still opens the other computer’s own interface.
