# Computers

Eva can use other computers over SSH: check whether they are reachable, show an agent's screen there, and forward local ports to remote model servers. If another computer has its own Eva, you can [see and manage its agents](#another-eva-on-a-saved-computer) from here.

All SSH operations rely on the OpenSSH client already installed on your computer (`eva-machines`). Eva does not implement its own SSH protocol or cryptography.

## Adding a computer

Open **Settings → Computers** in a browser on the computer that runs Eva, and choose **Add a computer**.

1. Enter the address and your user name there. `whoami` in a terminal of that computer shows the name, on Windows behind the backslash. If you leave the field empty, Eva takes the one from your SSH settings, else your user name on this computer. The address is a name, an IP address or a name from your SSH settings. Put another port behind it: `gpu-box:2222` or `ssh://user@gpu-box:2222`. **Look for computers** lists the names in your own SSH settings and, when Tailscale is installed, the computers in it. Eva does not search the network.
2. Choose **Connect**. The first time, Eva shows the fingerprint of the other computer's key and the command that shows it there. Compare the two, then choose **Yes, it is the same**. If the other computer runs Windows or takes no passwords, Eva shows the line to paste in the same step: the line prints the key there as well, so one walk is enough.
3. Eva tries the keys that already work on this computer. If the other computer refuses them, enter your password there once and choose **Sign in once**. Eva adds a key of its own to that account, checks that this key works, and forgets the password.

If you leave the name empty, Eva takes it from the address or from the other computer.

If the other computer takes no passwords, wants a second step, or asks for anything else, Eva shows one line instead. **No password? Paste a line** shows it at once. The page names the computer to paste it on and the program: a terminal on Linux and macOS, PowerShell as administrator on Windows. Eva looks every few seconds and goes on by herself when the line has worked, also when the other computer is away for a moment. The line adds Eva's key and keeps every other key. When the file with the keys was there before, a copy of it from before the first key of Eva lies next to it, with the ending `.before-eva` and the same file permissions. When the last key of Eva is taken off and every line of that copy is still in the file, Eva removes the copy again. At the end the line says "Done", or that you pasted it in another account than the one Eva signs in to.

**How the line gets there.** It holds no secret, so you can send it to the other computer in a mail or a chat. You can also carry nothing: if Eva runs on the other computer too, and SSH is switched on here, go there and run these commands. `laptop` is this computer, and `user` is your name on it.

```sh
eva machines add laptop user@laptop.local
eva machines pair laptop
eva machines connect-all
```

The last one also makes the way back.

**The PIN of Windows never works for SSH.** Only the password of the account does, and many people do not know theirs. Paste the line instead. It needs no password.

On the page, Eva on Windows always shows the line. If you know the password, `eva machines pair NAME` in a terminal there is shorter: OpenSSH asks for it itself. Elsewhere the password needs OpenSSH 8.4 or newer on the computer that runs Eva.

### Sign in again

**Sign in again** in the menu of a card, or `eva machines pair NAME` in a terminal, repairs the sign-in to a saved computer. Eva first looks what works already:

1. Eva's own key. Then there is nothing to do.
2. Your own keys and SSH settings. Eva asks once, and after your yes adds her key over that sign-in.
3. Another saved computer whose Eva signs in there. After one yes, that Eva adds the key of this one. This happens only when both know that computer by the same host key and also by the same name or address. The question says under which name and address the other one knows it. When only one of the two is the same, it is a question of its own, also after you compared the key.
4. Only when none of these works: your password, or the line to paste.

A yes counts for the question that you saw. If the way or the key of that computer is another one a moment later, Eva asks again. When you have compared the key of a saved computer, Eva keeps it, so a wrong password does not mean that you compare it again.

### Where the password goes

OpenSSH does the sign-in. Eva hands the password to it through a private socket that only your user can open, and only when OpenSSH asks for the password of that user on that computer. It answers no other question: not for the passphrase of a key, not for a new host key, not for a computer on the way. It gives the password out once and wipes it afterwards. The password is never part of a command, the environment, a file, a log or the audit entry.

### When it does not work

| Message | What to do |
|---|---|
| No answer | Check that the computer is on, awake and in the same network or VPN. A firewall there can keep SSH out, which looks the same as a computer that is off. Check that SSH is switched on there: see the next row. |
| SSH is switched off there | macOS: System Settings, General, Sharing, Remote Login. Fedora and other Linux: `sudo systemctl enable --now sshd` (on Ubuntu and Debian the service is called `ssh`). Windows: Settings, System, Optional features, add OpenSSH Server. Then run `Start-Service sshd; Set-Service sshd -StartupType Automatic` in PowerShell as administrator. |
| Name not found | Check the spelling, or use the IP address. |
| Sign-in refused | Choose **Sign in again** on the card. |
| Wait a moment | Its SSH server takes no connections from this computer for a while, because sign-ins failed. Wait a minute, then try again. |
| Key changed | It can be another computer, or its system was installed again. Eva stops and sends no password. If you know the reason, run the commands that Eva shows, one after the other. The last one signs in again, and you compare the new key. |

### The card of a computer

Each saved computer is one card with its system, whether it was online at the last check, and the version of the Eva there. The menu with three dots has **Check now**, **Sign in again**, **Screen setup**, **Remote sessions**, **Rename**, **Details** and **Remove**. The key exchange is under **Details**.

Computers can be added, renamed, signed in to and removed only in a browser on the computer that runs Eva, or in a terminal there.

## Adding a computer in the terminal

Save a computer under a short name (pass `--port <PORT>` if SSH does not use the default port):

```sh
eva machines add workstation user@192.0.2.10
```

```text
Saved computer workstation (user@192.0.2.10).
Next: eva machines pair workstation
```

List saved computers:

```sh
eva machines
```

```text
workstation  user@192.0.2.10  port: default  os: unchecked  require-pq: off  forwards: 0   last check: never checked
```

Then let Eva sign in to it:

```sh
eva machines pair workstation
```

The steps are [the same as on the page](#sign-in-again). The first time you compare the key of the other computer. Eva makes an Ed25519 key of her own for each computer, in her data folder. When a password is needed, OpenSSH asks for it in your terminal, and Eva never sees it. It is the password of your account on the other computer, and nothing appears while you type. If you do not know it, press Enter three times, and Eva shows the line instead. When a line has to be pasted, the command waits for it, up to ten minutes. The line stays good after that: paste it and run the command again. `--yes` answers the question whether Eva may add her key. It never says yes to a new host key.

A name can belong to one address only. When a computer has a new address, `eva machines add` says which commands give it the name.

## Connecting all your computers with each other

Eva can let all your computers sign in to each other, from one that reaches the others. Then you can work from each one, and none depends on this one.

- **On the page Computers**: **Connect all my computers with each other**.
- **In the terminal**: `eva machines connect-all`.

Eva first looks which directions work, and changes nothing. She lists the ones that are missing and asks once. After your yes she makes them one after the other. The Eva on each side makes a key of its own, and only its public half travels, over the connections that exist. The host key travels the same way, as OpenSSH checked it here, so nobody has to compare it again. Each side saves the other only after its key has worked. Eva never removes a line from a file with keys and never replaces a host key. When a computer already knows another one by a different key, for example because the system of `gpu-box` was installed again, nothing changes there and Eva says so. Go to that computer and run `eva machines pair gpu-box`. It says that the key changed and shows the commands that remove the old entry, save the computer again and sign in. The same holds for a computer that is saved there and was never signed in to: run `eva machines pair gpu-box` there first. Such an entry is used only when the right key answers at the address that you saved, and Eva never points it at another one.

A computer that this one has never signed in to cannot be connected. Eva names the command for it: `eva machines pair windows-box`. When SSH is switched off on this computer, she says that once, with the step for this system.

This needs an Eva of this version or newer on every computer. When Eva runs on Windows in a window without administrator rights, she may not write the key file of administrators there. Then she shows one line to paste.

**What one computer can do to the others after that.** Every connected computer opens every other one, as the account that you use there. So a computer that is stolen while it is unlocked, or a program that runs there as you, reaches all of them, and the connections stay after you have closed that session.

- **Before**, somebody with such a session on *this* computer already had a shell on the others, and could add keys there without Eva. Connecting gives the same to all the others.
- **The Eva that is asked** takes the request only from the command `eva other-eva --introduce`, run as your user there, so somebody must be signed in there already. She refuses programs that she started for an agent. She cannot see who sits at the other computer. The Eva there asks its person before it sends anything. An agent there that may run `ssh` freely could add keys without Eva as well.
- **It does not allow [free work](safety.md#working-freely-on-another-computer).** That stays a yes on each computer.
- **Each change is in the activity log** of the computer that was asked, when Eva runs there.
- **After a computer was stolen**, take its keys off the others. A key of Eva ends in `eva-`, sixteen letters and digits, and the name of the computer it came from (for example `eva-0123456789abcdef-laptop`; older keys end after the sixteen characters without a name). Delete the lines of the stolen computer — and any older unnamed Eva keys — from `~/.ssh/authorized_keys` on each other computer, on Windows from `C:\ProgramData\ssh\administrators_authorized_keys`, and connect any affected computer again if needed. Also remove the stolen one under **Computers**.

If you do not want that, do not connect them. Every computer keeps working with this one.

## When a computer does not answer

Eva remembers under which address and which name a computer answered, and the key it showed. When it does not answer, she looks for it under its other names: its name in the network (`gpu-box.local`), the name in your SSH settings and the address of the last time. **She accepts another address only when the same host key answers there.** A computer with another key is never accepted, whatever its name is. Which key a computer showed is read only from what OpenSSH itself says before the other computer can print anything. The name and address that you saved stay as they are. `eva machines`, and **Details** in the menu of the card, say where the computer answers now.

She looks again by herself, first after a minute and then more and more rarely, at least once an hour. She does not try again when the computer refused her key or showed another one. That needs you, and the card says in one sentence what to do. `eva machines` and `eva doctor computers` say the same.

A name that ends in `.local` can take a Mac five seconds to find, because it first waits for an address of the newer kind. Eva asks only for the older kind, and uses the address that worked the last time first.

## Checking a computer

Test the connection and report the remote operating system and negotiated SSH key exchange algorithm:

```sh
eva machines check workstation
```

You can also choose **Check now** in the menu of a card on the page **Computers**.

## Post-quantum hybrid key exchange

When OpenSSH connects, Eva parses the negotiated key exchange algorithm from OpenSSH's output. If the negotiated algorithm is one of OpenSSH's hybrid post-quantum key exchanges:

- `mlkem768x25519-sha256`
- `sntrup761x25519-sha512`

Eva reports the connection as protected against future quantum computers.

To require hybrid post-quantum key exchange for a specific computer:

```sh
eva machines require-pq workstation on
```

```text
Post-quantum key exchange for workstation (user@192.0.2.10): on.
```

When `require-pq` is `on`, Eva passes `-o KexAlgorithms=mlkem768x25519-sha256,sntrup761x25519-sha512` to OpenSSH. If the remote server does not support either hybrid algorithm, OpenSSH refuses the connection instead of falling back to classical-only key exchange. Turn it off again with `eva machines require-pq workstation off`.

## Forwarding a model server port

Forward a remote model server port to `127.0.0.1` on this computer over SSH. Preview the `ssh` command without starting anything using `--dry-run`:

```sh
eva machines forward workstation 8081 --dry-run
```

```text
ssh -o ConnectTimeout=7 -o ServerAliveInterval=20 -o BatchMode=yes -o StrictHostKeyChecking=yes -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:41391:127.0.0.1:8081 user@192.0.2.10
```

Pass `--local-port <LOCAL_PORT>` (1024 to 65535) to pick a specific local port on `127.0.0.1`; Eva refuses if that port is already taken:

```sh
eva machines forward workstation 8081 --local-port 18081 --dry-run
```

```text
ssh -o ConnectTimeout=7 -o ServerAliveInterval=20 -o BatchMode=yes -o StrictHostKeyChecking=yes -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:18081:127.0.0.1:8081 user@192.0.2.10
```

If `require-pq` is `on` for that computer, `eva machines forward` adds `-o KexAlgorithms=mlkem768x25519-sha256,sntrup761x25519-sha512` so OpenSSH refuses to connect unless the remote host negotiates a hybrid post-quantum key exchange.

```text
ssh -o ConnectTimeout=7 -o ServerAliveInterval=20 -o BatchMode=yes -o StrictHostKeyChecking=yes -o KexAlgorithms=mlkem768x25519-sha256,sntrup761x25519-sha512 -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:40053:127.0.0.1:8081 user@192.0.2.10
```

Eva reuses a live forward when you repeat the same request. In **Models → Local models**, enter the local port to find the models served by the other computer. Leave the tunnel open while using the model.

To see which forwards are running, use

```sh
eva machines forwards
```

```text
No forwards started by Eva. Start one with: eva machines forward <name> <remote-port>
```

To close a forward, give Eva the computer name and **remote** port. Eva checks the process name and start time before stopping SSH.

```sh
eva machines unforward workstation 8081
```

## Open the Eva of another computer

Work in the whole Eva of a saved computer as if you sat there: her chats, agents, Work and models, also a model server that only that computer reaches.

- **In the web interface**: choose **Open its Eva** in the menu of the computer in the side bar, or on its card in **Computers**. Its Eva opens in a tab of its own.
- **In the Mac app**: choose it under **Computers** in the menu bar item or in the **Window** menu. Its Eva opens in a window of its own. When the app starts, it opens the last one again if that computer answers then.
- **In the terminal**: `eva machines open gpu-box` opens the page **Computers**, where **Open** goes on.

You are signed in at once. The title says **Eva on gpu-box**, the name stands where Eva's own is, and a purple line runs across the top. Everything on these pages belongs to that computer. Where a text says **this computer**, it means that one.

This works on the computer you sit at, for computers whose Eva this one can ask over SSH. Both sides need a version of Eva that can do this, and SSH there has to allow forwarding (`AllowTcpForwarding`).

| What happens | What you see |
|---|---|
| The connection breaks, or this computer was asleep | The page says that the other computer does not answer. Eva connects again by herself, and the page goes on where it was. |
| You reload the page | The sign-in is gone, because it is kept only in the page. Choose **Open again**. In the Mac app, **Reload** does this for you. |
| Eva is stopped there | **Start it** starts her with `eva service start`. This needs an Eva that starts by herself on that computer. |
| You close the tab or the window | The SSH connection ends a minute or two later, unless another page uses it. |
| You remove the computer | The way there ends at once. A page that is still open gets nothing any more. |

**What does not work this way:** an app or account whose sign-in comes back to `127.0.0.1` finishes only in a browser on that computer, or with the address copied into Eva where she offers it. A link opened in another tab is not signed in there.

[Who can use it and what is kept](safety.md#the-eva-of-another-computer) is part of the safety page.

## Another Eva on a saved computer

You can run one Eva on this computer and a second one on another, for example one that is always on. Add the other computer as above. As soon as a [check](#checking-a-computer) has reached it, Eva looks by herself whether it has its own Eva. **Look for Eva** on its card in **Computers** does it again. In the terminal:

```sh
eva machines agents gpu-box
```

Eva connects with OpenSSH and runs `eva overview --json` there. It needs no password, sign-in token or open port on the other side: whoever may sign in over SSH as that account may already use its `eva` command. The other computer needs a running Eva of a version that has this command.

### What you see

- **The side bar of Chat** has one group for each computer: this one, and every other one whose Eva has answered. [All computers in the side bar](web.md#all-computers-in-the-side-bar) says how to use it.
- **Computers** has one line for each: its name and nicknames, whether it answers, and what it needs when it does not. On the computer you sit at, **Open its Eva** [opens that Eva](#open-the-eva-of-another-computer). Elsewhere it leads to its `https` web address, when its settings have one (`server.public_url`).
- **Routines** lists the routines there under the name of their computer.
- **Today** has one line for each chat or session there that needs you. It opens that chat here.

The answer holds names, engines, model names, schedules and states, and the titles of chats and sessions. It holds no notes, routine requests, keys or folder paths. Eva takes out the passwords and keys that she knows or recognizes. Run `eva overview` on a computer to see what its Eva tells about itself.

Eva checks every answer against a fixed form and size, shows it as plain text and never carries anything out because of it. An answer with anything unexpected is not used at all.

### Who works there

`eva machines agents` shows it under **Working now**. In the side bar the sessions stand among the chats, and what Eva did not start is one folded line at the end of the group:

- **The live sessions of the Eva there**, each with its title, agent, project and state. The ones that need you are at the top.
- **Agents that Eva did not start**: OMP, Claude Code, Codex, Pi, FreeHand, Antigravity, opencode, Gemini, Hermes and OpenClaw, when the account you sign in with runs them. In the side bar such a line has the program and the last part of its folder, and never what somebody asked it. The terminal also shows the title of the conversation, the name of its tmux session and when it last wrote. Without a title of its own that is the first thing its person asked for. Eva cannot tell whether one of these waits for you.
- **Services**: Hermes or OpenClaw without a terminal is one line, not an agent.

An agent without a terminal counts only when it has a conversation open. Agents that another agent started are left out. The title and the time come from the conversation that the program has open. Eva finds it for OMP, Pi, Codex and Claude Code. The others show only their program and folder.

Choose the line of such a program to look at its screen: the text that its tmux pane shows now, without colors. In the terminal, `eva machines agents gpu-box --screen review` prints it for the tmux session `review`. Lines that seem to hold a password or key are hidden. You cannot type there. This needs the terminal switched on in both Evas (`terminal.enabled` in `eva.toml`), because it shows what a terminal shows. A line opens only when the agent is in front in a tmux pane that is not scrolled back. On a Mac, tmux often reports Claude Code under its version number. Eva then shows the agent, but not its screen.

**Find an earlier session…** in the menu of the group lists the conversations of all agent programs there, and those of Eva that have ended. Eva asks for them when you open the list. The terminal prints the newest five.

This needs an Eva there that has it too. With an older one you see her own sessions, agents and routines, and a line that says what an update adds. Windows shows no agents that Eva did not start.

### When Eva asks

Eva asks a computer once after a check has reached it, and when you choose **Look for Eva**. After it has answered, Eva keeps one SSH connection to it open while a page of Eva is visible. News from there comes over it by itself, and Eva closes it five minutes after the last such page. In the background Eva asks for these only while a chat waits for a result from that computer, and for at most a day. Whether a computer [is back](#when-a-computer-does-not-answer) is only a check of the connection. See [Work on your other computers](other-computers.md). **Leave out of this list** in the menu of the group ends this until you choose **Show in the side bar again** on its card.

To end the access of a computer, take its key out of `~/.ssh/authorized_keys` on the other one. The connection that is open ends within seconds then. Where the keys are kept in another way, for example by a central sign-in service, it ends after ten minutes at the latest, because each connection is made new by then.

A computer that does not answer is tried again after a minute, then after longer and longer breaks of up to an hour, and only while somebody looks. A press on one of its chats tries it at once.

The last answer stays in Eva's database, so the list is there at once after a restart. If a computer does not answer, the page keeps the earlier answer, says since when and names the reason:

| Message | What to do |
|---|---|
| It did not answer | Check that the computer is on and connected. |
| Its key is new or has changed, or it refused the sign-in | Choose **Sign in again** in the menu of its card, or run `eva machines pair <name>`. |
| There is no `eva` command | Install Eva there. An Eva that runs only in a container cannot be reached this way. Use its web address. |
| Its Eva is too old or newer | Update Eva on the computer that is behind. Until then the card shows its version and whether it runs. An Eva with the same version number can still be too old when this one is not published yet. |
| Its Eva is not running | Run `eva service start` there. |

### What you can do there

Turn a routine on or off or choose **Run now** on the page **Routines**. Read a chat or a session, write to it, answer its questions and stop it in the middle of the page; see [Work on your other computers](other-computers.md#on-the-page). Each action is one fixed request with the id of something the other Eva listed. Both computers write it to their audit log. If the connection breaks before the answer arrives, Eva says that it may have been done all the same. Look again before you repeat it.

### Copy an agent

Choose **Copy to…** on an agent, or **Copy an agent from there…** in the menu of the other computer in the side bar. This works in a browser on the computer that runs Eva, on macOS, Linux and Windows. The other Eva must run on macOS or Linux. In the terminal, on macOS and Linux:

```sh
eva machines copy-agent Reviewer gpu-box
eva machines copy-agent Reviewer gpu-box --from-there
```

Eva first shows every text that will be copied and whether it is new, changed or the same on the receiving side. To compare, an agent that leaves this computer sends only names, schedules and fingerprints of its texts. The texts follow after you confirm. If either side changes in between, Eva copies nothing and asks you to review again.

| Copied | Stays where it is |
|---|---|
| Name, role, instructions, look and style | Chats, notes and memory |
| Skills from the skill library, as text | Skills that come from folders on the computer |
| Routines: name, request and schedule | Connected accounts, keys and sign-ins |
| The limits **Read-only** and **Ask before changes**, for a new agent | Model, project, screen and extra permissions |

- **Copied routines are always switched off.** A changed routine that was on there is switched off too, and the review says so.
- **A new agent starts without connected accounts.** Eva lists what you still have to choose there.
- **An agent that is already there keeps its own model, accounts, project and permissions.** Eva finds it by name, then by id. If these point to two different agents, Eva stops.
- **A changed skill also changes for other agents that use it there.** The review names them. The earlier text stays among the versions of that skill.
- **A text that seems to hold a password or key stops the whole copy.**

If a part cannot be saved, Eva names it. Copy again to do the rest.

## Removing a computer

Choose **Remove** in the menu of its card. Eva forgets the computer and deletes its own key for it. Leave **Also take Eva's key off that computer** ticked to remove only this computer's key there too. When no key of any Eva remains in that file and every line of the `.before-eva` copy is still there, Eva also deletes the `.before-eva` copy; otherwise the copy stays with the same file permissions as the key file. If the computer is off, Eva removes it here and tells you that the key is still there.

In the terminal, remove a saved computer, try to take Eva's key off it when reachable, and end any Eva-started forwards for it (when unreachable, one line names the key to delete there):

```sh
eva machines remove workstation
```

Without a terminal and without `--yes`, Eva exits with failure code `2`:

```text
This command needs an answer and there is no terminal; pass --yes to remove the saved computer without asking.
```

Pass `--yes` to remove without asking:

```sh
eva machines remove workstation --yes
```

```text
Removed saved computer workstation (user@192.0.2.10).
Your own SSH settings, keys, and known_hosts stay untouched.
```
