# Connect the iPhone app

Eva has a native iPhone app for chat, the approvals inbox, voice notes and an Ops area. This page shows how to connect it to the computer Eva runs on, in one step: run `eva phone` at the computer and scan the code with the phone.

The iPhone app is not available yet: it is coming to TestFlight as a public beta in the coming weeks. It is not on the App Store, and there is no Android app. Until then, and on any phone, use the [web interface](web.md) in the browser; it works at phone width. The steps below are for a phone that has the app.

## What you need

- Eva set up on a computer: `eva setup` has run, so a sign-in token exists, and `eva-d` is running (`eva service status`). See [Setup and service](setup-and-service.md).
- An Eva new enough to pair a phone: its `GET /api/health` lists the feature `phone_pairing`.
- A way for the phone to reach that computer. By default Eva listens only on the computer itself (`127.0.0.1:4310`), which a phone cannot reach. [Ways to reach the computer](#ways-to-reach-the-computer) lists the choices.
- The Eva app on the iPhone.

## Connect in one step

At the computer Eva runs on, in a terminal (also over SSH):

```sh
eva phone
```

Eva makes a one-time code and draws it in the terminal:

```text
Scan this code with the Eva app on your iPhone.

The phone will try these addresses, in this order:
  Same network  http://192.168.1.20:4310
  VPN           http://100.101.102.103:4310
  Internet      https://eva.example.com

  (the code, drawn with block characters)

Or open this link on the phone:
eva://pair?v=1&name=studio&u=http%3A%2F%2F192.168.1.20%3A4310&u=...&code=<code>

This code works once and for 10 minutes.
Plain http:// on the home network is not encrypted. Use it only on a network you trust.
Waiting for the phone to connect (press Ctrl-C to stop)...
✓ iPhone is connected.
```

Open the Eva app on the iPhone and scan the code. The app tries the addresses in the order shown, keeps the first one that answers, and hands the code to Eva. Eva answers with the sign-in token, and the phone is connected. `eva phone` waits until that happens or the code runs out; Ctrl-C stops waiting and cancels the code.

The same thing is in the web interface: **Settings → Phone → Show a code**.

Options:

```sh
eva phone [--url <https://…>]... [--name <name>] [--no-wait] [--no-qr]
eva phone status
eva phone forget <url>
```

- `--url` also offers this address, for example `https://eva.example.com`. Repeat it for more than one. Eva remembers these addresses in `<EVA_HOME>/phone-addresses.json` and offers them every time; `eva phone forget <url>` removes one. Plain `http://` is accepted only for home-network, VPN (`100.64.0.0/10`, `*.ts.net`), `.local` and loopback addresses; anything else must be `https://`.
- `--name` is the name the phone shows for this computer. By default it is the computer's host name.
- `--no-wait` prints the code and exits.
- `--no-qr` prints the link without drawing the code, for terminals that cannot show it.
- `eva phone status` says whether a code is waiting, which phone connected last (or which browser, after `eva connect`), and which addresses are saved.

When the phone has no address it could use, `eva phone` prints the three ways to make the computer reachable and exits with code `2`; no code is made.

## Ways to reach the computer

| Way | When to use it | What to do |
| --- | --- | --- |
| Same Wi-Fi | The phone and the computer are on the same home or office network. | `eva serve lan --apply`, then restart Eva (`eva service restart`). Eva then listens on the network and `eva phone` offers `http://192.168.1.20:4310`. |
| Tailscale or another VPN | You want the phone to reach Eva from anywhere, without opening ports. | Install the VPN on both, and let Eva listen beyond the computer itself (`eva serve lan --apply`, restart). `eva phone` offers the VPN address (`100.64.0.0/10`) on its own. With `tailscale serve` you get an `https://studio.tail1234.ts.net` address; add it with `eva phone --url https://studio.tail1234.ts.net`. |
| Public https address | The computer is a server, or you already use Cloudflare Tunnel or a reverse proxy. | Set up the tunnel or proxy as in [Hosting](hosting.md), then `eva phone --url https://eva.example.com`. If Cloudflare Access protects the address, enter its service token in the app. |
| SSH tunnel | Testing in the iOS Simulator on a Mac while Eva runs on another computer. | `ssh -N -L 4310:127.0.0.1:4310 user@server`, then on the server `eva phone --url http://127.0.0.1:4310`. Forget that address afterwards (`eva phone forget http://127.0.0.1:4310`): on a real phone, `127.0.0.1` is the phone itself. |

`eva serve lan` is a dry run until you pass `--apply`; it refuses to listen on the network without a sign-in token unless you add `--generate-token`. See [Commands](commands.md#eva-serve).

## A server reached over SSH

Eva runs fine on a computer with no screen. Everything below happens in your SSH session.

1. Install Eva from a release bundle as in [Getting started](getting-started.md), then run setup:

   ```sh
   eva setup
   ```

2. Make the server reachable. On the same network or a VPN:

   ```sh
   eva serve lan --apply
   eva service restart
   ```

   For a public address, put Eva behind Cloudflare Tunnel or a reverse proxy instead ([Hosting](hosting.md)) and keep it on `127.0.0.1`.

3. Connect the phone:

   ```sh
   eva phone
   ```

   The code is drawn in the terminal with block characters, so you can scan it straight off your laptop screen. Add `--url https://eva.example.com` when the server has a public address. If your terminal shows the code wrongly, use `--no-qr` and open the link on the phone instead.

## Connecting without a camera

- **Open or paste the link.** Send the `eva://pair?…` line to the phone (for example with a note you sync) and open it there, or paste it into the app. It holds the same one-time code as the drawn code.
- **Type the address and the token.** In the app, enter the address (for example `http://192.168.1.20:4310`) and the sign-in token. `eva setup token --copy` puts the token on the computer's clipboard; it is never printed.

## What the code is, and what it is not

- The code is 128 random bits from the operating system, written as 32 characters. It works **once** and for **10 minutes**. A new code replaces one that is still waiting; that includes a code made by `eva connect` for a browser on another computer ([Run Eva on a server](server.md)), because only one code waits at a time. Five wrong codes cancel the waiting one; after ten failed tries in ten minutes from one address, Eva answers "too many tries" for a while.
- The code is not the sign-in token. When the phone hands over the right code, Eva gives it the **same sign-in token** the web interface uses. Anyone holding the code within those 10 minutes can do that, so treat the drawn code like a password while it is on screen. To take access away from a phone later, change the token (see [Maintenance](maintenance.md#rotating-eva_api_bearer_token)); every phone and browser then signs in again.
- Only a person can hand out a code: when Eva itself started `eva phone` (a worker, a chat command or a check), it refuses.
- Eva writes `phone_paired` and the phone's name to its audit trail. The token and the code are never written to a log.
- On a home network the address is plain `http://`: what the phone and Eva send is not encrypted on that network. A VPN, `tailscale serve` or an `https://` address encrypt it.
- The phone gets the same access as the web interface, no more. Raising the safety level stays at the computer Eva runs on; a phone can only lower it. See [Safety](safety.md#who-may-change-it).

## Troubleshooting

- **The VPN hides the local network on Linux.** If the normal route selects a VPN address, Eva checks the main routing table with the system `ip` tool. It offers a local address only when one active physical interface has an unambiguous private source address. If that check fails, you can still supply an address with `--url`.
- **The phone cannot reach any address.** Check that the phone is on the same Wi-Fi (not a guest network), or that the VPN is on at both ends. Check that Eva listens beyond the computer itself: `eva phone` notes when it listens only on `127.0.0.1`. From another computer on the same network, `curl http://192.168.1.20:4310/api/health` should answer.
- **The code expired.** Run `eva phone` again; each run makes a fresh code.
- **A firewall blocks the port.**
  - macOS: System Settings → Network → Firewall → Options, and allow incoming connections for `eva-d`.
  - Windows: allow `eva-d.exe` on Private networks when Windows asks, or run `New-NetFirewallRule -DisplayName "Eva" -Direction Inbound -Protocol TCP -LocalPort 4310 -Action Allow -Profile Private`.
  - Linux: for example `sudo ufw allow 4310/tcp`.
- **"This Eva is too old".** The app needs an Eva whose `GET /api/health` lists `phone_pairing`. Check for a newer version with `eva update` and upgrade as in [Maintenance](maintenance.md#checking-for-updates-safely).
- **"No sign-in token is set".** Run `eva setup` on the computer first.

For the routes behind all this, see [Newer API](api-newer.md#phone-pairing).
