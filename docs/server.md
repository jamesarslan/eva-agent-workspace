# Run Eva on a server, control it from your laptop

Eva runs fine on a computer with no screen: a home server, a GPU box under the desk, a rented VPS. You use it from the browser on your laptop. This page shows how to get there with one command: run `eva setup --server` on the server and open the link it prints. Nobody has to copy the sign-in token by hand.

## What you need

- A terminal on the server, for example over SSH.
- Eva installed there from a release bundle or from source; see [Getting started](getting-started.md).
- A way for the laptop to reach the server: the same home or office network, a VPN such as Tailscale on both, or an `https://` address from a tunnel or reverse proxy.

## One command

Typed on the server:

```sh
eva setup --server
```

It does everything `eva setup` does (the data folder, the sign-in token, the start-up unit, the safety level; see [Setup and service](setup-and-service.md)) and then three things more:

1. It writes `[server].bind = "0.0.0.0:<port>"` to `eva.toml`, so that Eva listens on every network address of the server and not only on the server itself. The port is the one already in `eva.toml` (`4310`, unless that was taken when the file was made); `--port <PORT>` picks another one.
2. It restarts Eva and waits until Eva answers again, for about 30 seconds at most.
3. It asks Eva for a one-time link, prints it and waits for the browser, exactly as `eva connect` does:

   ```text
   Server: Eva's listening address in /home/user/.eva-runtime/eva.toml is now 0.0.0.0:4310 (it was 127.0.0.1:4310).
   Restarted eva-d.service via systemd.

   Open one of these links in the browser on your other computer:

     Same network  http://192.168.1.20:4310/app/#pair=<code>
     VPN           http://100.64.0.10:4310/app/#pair=<code>

   Or open Eva in that browser and paste this code into the sign-in box:
     <code>

   The link and the code work once and for 10 minutes. Anyone who has them in that time can sign in.
   Plain http:// on the home network is not encrypted. Use it only on a network you trust.
   Waiting for the browser to connect (press Ctrl-C to stop)...
   ```

Open one of the links in the browser on your laptop. The page says **Sign in to Eva** and shows one button, **Connect this browser**. Press it. The browser is signed in, and the terminal on the server says so (`✓ Firefox on Linux is connected.`). Step 4 of [Step by step](#step-by-step) says more about that page.

Before anything changes, the plan shows what `--server` adds, under the safety level, and setup asks whether to apply it (`--yes` skips the question):

```text
Server: Eva will listen on every network address of this computer (0.0.0.0:4310), not only on the computer itself.
        Eva is restarted for that. Setup then prints a one-time link to open in the browser on your other computer.
        Anyone who can reach that port still needs the sign-in token or a one-time link. Plain http:// on a home network is not encrypted.
```

`eva setup --server --dry-run` shows the plan with these lines and changes nothing.

What to know before you run it:

- **Who can reach Eva afterwards.** Every computer that can reach that port of the server. Each of them still needs the sign-in token or a one-time link to get in. On a home network the address is plain `http://`, which is not encrypted; see [What the link is, and what it is not](#what-the-link-is-and-what-it-is-not).
- **On a server where Eva is already set up** the command is safe to run again. Setup keeps the `eva.toml`, the sign-in token and the start-up unit that are there, asks about the safety level again (Enter keeps the level chosen before), and then only changes the listening address, restarts Eva and prints a new link. The other lines of `eva.toml` stay as they are.
- **A port that is taken.** When another program, or another copy of Eva, already listens on the port, setup says so and changes nothing. Choose a free one: `eva setup --server --port 4555`.
- **No start-up unit.** When this install has no start-up unit, for example a new install set up with `--no-autostart`, there is nothing setup can restart. It writes the listening address, prints the command that starts Eva by hand, and names `eva connect` as the command to run after that.
- **`--json`** makes no link and does not wait for a browser. Setup writes the listening address, restarts Eva and waits until it answers; the JSON document then has a `server` part (`bind`, `port`, `applied`, `restarted`, `next_commands`, and `problem` when something stopped it) and never the sign-in token. Run `eva connect` for the link.
- **When Eva does not answer** within about 30 seconds after the restart, setup says so, names `eva service logs`, and exits with code `1`; the listening address stays written. When the link runs out before a browser connects, the exit code is `1` too, as for `eva connect`; setup itself is done then, and `eva connect` makes a new link.
- **Only a person can do this.** When Eva itself started `eva setup --server` (a worker, a chat command or a check), it refuses and changes nothing.
- **With a public `https://` address** through a tunnel or reverse proxy ([Hosting](hosting.md)), do not use `--server`: Eva can stay on `127.0.0.1`. Follow the steps below, leave out step 2, and give the address in step 3 with `--url`.

## Step by step

The same by hand: for a server where you want to do one step at a time, or where only some of the steps are still to do. Everything below is typed on the server.

1. Set Eva up. This makes the data folder, the sign-in token and the start-up unit:

   ```sh
   eva setup
   ```

2. Let Eva listen beyond the server itself. After `eva setup`, Eva listens only on the server itself (`127.0.0.1`, port `4310` unless that was taken), which another computer cannot reach.

   ```sh
   eva serve lan --apply
   eva service restart
   ```

   `eva serve lan` is a dry run until you pass `--apply`. It refuses to listen on the network when no sign-in token is set; `eva setup` has made one. See [Commands](commands.md#eva-serve).

   If the server has a public `https://` address through a tunnel or reverse proxy ([Hosting](hosting.md)), skip this step, keep Eva on `127.0.0.1`, and give that address in step 3 with `--url`.

3. Ask for a one-time link:

   ```sh
   eva connect
   ```

   ```text
   Open one of these links in the browser on your other computer:

     Same network  http://192.168.1.20:4310/app/#pair=<code>
     VPN           http://100.64.0.10:4310/app/#pair=<code>

   Or open Eva in that browser and paste this code into the sign-in box:
     <code>

   The link and the code work once and for 10 minutes. Anyone who has them in that time can sign in.
   Plain http:// on the home network is not encrypted. Use it only on a network you trust.
   Waiting for the browser to connect (press Ctrl-C to stop)...
   ```

   With an `https://` address: `eva connect --url https://eva.example.com`. Eva remembers the address and offers it every time; `eva phone forget <url>` removes it (the list is shared with [`eva phone`](phone.md)).

4. Open one of the links in the browser on your laptop. The page says **Sign in to Eva** and shows one button, **Connect this browser**. Press it. The browser is signed in, and the terminal on the server says so:

   ```text
   ✓ Firefox on Linux is connected.
   ```

   **Stay signed in on this browser** starts switched off when the address in the browser is another computer's (anything but `127.0.0.1` or `localhost`). Left off, the browser forgets the sign-in when you close the tab, and you connect again with a new `eva connect`. Switch it on for a laptop only you use.

## Work from the browser

Once the browser is connected, everything below happens in it. Nothing needs a terminal on the server.

- **Start a run.** Open **Runs** and press **New run**. Pick a folder on the server, write the task, choose **Look into it and ask me first** (the agent plans and waits for your answer before it changes anything) or **Make the change**, and pick the agent. The agent starts as Eva's first pick; change that in Settings.
- **Answer a run that waits for you.** A waiting run shows its plan and questions. **Reply** sends your answer or notes back to the agent. **Reply and do it** asks once more, then tells the agent to go ahead and make the changes.
- **Approve from the chat.** When a chat asks to start a run, its approval card shows in the chat, in both the web interface and the older page at `/`. In the web interface the card has a **Folder** and an **Agent** choice, so you can move the run before you approve it. Inbox lists the same cards.
- **A chat in a project works in the project.** A run started from a chat that belongs to a project starts in the project's folder, unless you name another folder or the scratch folder. See [Projects](projects.md).

### Where a run may start

Eva starts a run only in one of these folders, or in a folder inside one:

- your main project (`[workbench] default_repo` in `eva.toml`);
- the scratch folder for one-off jobs (`[workbench] scratch_repo`, `~/eva-scratch` unless set);
- the folder of a project that is switched on;
- a folder listed under `[workbench] run_folders`.

```toml
[workbench]
default_repo = "/home/user/demo-repo"
run_folders = ["/home/user/work", "~/experiments"]
```

If `default_repo` is your home folder or the root of the disk (as `"."` can be for a service started there), only that folder itself counts, not the folders inside it: list those, or add them as projects. For any other folder Eva starts nothing and says which setting to change. [Who does the work](who-does-the-work.md#the-folders-a-run-may-start-in) has the details.

### Upgrading from 0.11

Before 0.12, a run could start in any folder on the server. If you start runs in folders other than your main project, list them under `run_folders` or add them as projects before you upgrade. Otherwise runs started there from chat, the browser or the message bot are refused, with a sentence that names the setting. Runs you start yourself with `wb run` in a terminal are not affected.

## When the link does not open

The link is only an address of Eva's web interface with the code at the end. If none of the printed addresses works from the laptop, you can still use the code:

1. Open Eva in the laptop's browser at the address you normally use, for example `http://192.168.1.20:4310/app/`.
2. Paste the code from the terminal into the box **Access token or one-time code** and press **Sign in**. Pasting the whole link works too.

Other things to check:

- **"Eva only listens on this computer".** Do step 2 of [Step by step](#step-by-step), then run `eva connect` again; or run `eva setup --server`, which does both.
- **"This link was used or has run out."** Each link works once and for 10 minutes. Run `eva connect` again for a new one.
- **A firewall blocks the port.** See the firewall notes in [Connect the iPhone app](phone.md#troubleshooting); they apply to a browser the same way.
- **Through an SSH tunnel instead of the network.** Keep Eva on `127.0.0.1`, open the tunnel on the laptop (`ssh -N -L 4310:127.0.0.1:4310 user@server`), and on the server run `eva connect --url http://127.0.0.1:4310`. The link then leads through the tunnel. Remove the address afterwards with `eva phone forget http://127.0.0.1:4310`.

## Eva in Docker

The container image has the `eva` command. Run it inside the running container:

```sh
docker exec -it eva eva connect
```

With Docker Compose: `docker compose exec eva eva connect`.

A container usually has its own network, so the addresses Eva finds are the container's own, inside Docker's network. Another computer cannot open those. Do not use the printed link then: open Eva at the address you normally use for it (the port you published, or your `https://` address) and paste the code, as in [When the link does not open](#when-the-link-does-not-open). When Eva finds no address at all, `eva connect` says so and prints only the code.

If Eva has a public `https://` address, `docker exec -it eva eva connect --url https://eva.example.com` prints a link with that address as well.

Server mode (`deploy/docker/compose.server.yml`, started with `deploy/docker/server-up.sh`) is different: the container uses the server's own network, so the addresses Eva finds are the server's, and the printed link works from another computer. Run `docker exec -it eva-server eva connect` (the container is named `eva-server` unless `EVA_CONTAINER` says otherwise). See [server mode](hosting.md#use-the-tools-already-installed-on-the-server-server-mode).

## What the link is, and what it is not

- The link carries a one-time code, not the sign-in token. The code is 128 random bits from the operating system. It works **once** and for **10 minutes**. A new `eva connect` or `eva phone` replaces a code that is still waiting. Five wrong codes cancel the waiting one; after ten failed tries in ten minutes from one address, Eva answers "too many tries" for a while.
- The code sits after the `#` in the link. A browser does not send that part of an address to a server when it opens the page, so the code is not in a request line. Eva's page takes the code out of the address bar as soon as it loads, keeps it only in the page's memory (never in the browser's storage), and sends nothing until you press **Connect this browser**. Then it sends the code once, in the body of one request.
- When the browser hands over the right code, Eva gives it the **same sign-in token** every browser and phone uses. Anyone who opens the link, or pastes the code, first and within those 10 minutes is signed in. Treat both like a password while they are on screen, and send them to nobody.
- On a home network the address is plain `http://`: what the browser and Eva send, the sign-in token included, is not encrypted on that network. Use it only on a network you trust. A VPN or an `https://` address encrypts it.
- There is one sign-in token for the whole install. **Sign out** in a browser removes the token from that browser. To take access away from a browser you can no longer reach, change the token ([Maintenance](maintenance.md#rotating-eva_api_bearer_token)); every browser and phone then signs in again. There is no way to sign out one device from the server.
- Only a person can hand out a link: when Eva itself started `eva connect` or `eva setup --server` (a worker, a chat command or a check), it refuses.
- Eva writes `browser_paired` and the browser's name (such as "Firefox on Linux") to its audit trail. The token and the code are never written to a log.
- The browser gets the same access as the web interface on the server itself, no more. Raising the safety level stays at the computer Eva runs on; a browser can only lower it. See [Safety](safety.md#who-may-change-it).

For the commands' options see [Commands](commands.md#eva-setup) (`eva setup --server`) and [Commands](commands.md#eva-connect) (`eva connect`); for the routes behind them see [Newer API](api-newer.md#phone-pairing).
