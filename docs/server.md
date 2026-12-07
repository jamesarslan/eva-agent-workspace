# Run Eva on a server, control it from your laptop

Eva runs fine on a computer with no screen: a home server, a GPU box under the desk, a rented VPS. You use it from the browser on your laptop. This page shows how to connect that browser in one step: run `eva connect` on the server and open the link it prints. Nobody has to copy the sign-in token by hand.

## What you need

- A terminal on the server, for example over SSH.
- Eva installed there from a release bundle or from source; see [Getting started](getting-started.md).
- A way for the laptop to reach the server: the same home or office network, a VPN such as Tailscale on both, or an `https://` address from a tunnel or reverse proxy.

## Connect in four steps

Everything below is typed on the server.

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

## When the link does not open

The link is only an address of Eva's web interface with the code at the end. If none of the printed addresses works from the laptop, you can still use the code:

1. Open Eva in the laptop's browser at the address you normally use, for example `http://192.168.1.20:4310/app/`.
2. Paste the code from the terminal into the box **Access token or one-time code** and press **Sign in**. Pasting the whole link works too.

Other things to check:

- **"Eva only listens on this computer".** Do step 2 above, then run `eva connect` again.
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

## What the link is, and what it is not

- The link carries a one-time code, not the sign-in token. The code is 128 random bits from the operating system. It works **once** and for **10 minutes**. A new `eva connect` or `eva phone` replaces a code that is still waiting. Five wrong codes cancel the waiting one; after ten failed tries in ten minutes from one address, Eva answers "too many tries" for a while.
- The code sits after the `#` in the link. A browser does not send that part of an address to a server when it opens the page, so the code is not in a request line. Eva's page takes the code out of the address bar as soon as it loads, keeps it only in the page's memory (never in the browser's storage), and sends nothing until you press **Connect this browser**. Then it sends the code once, in the body of one request.
- When the browser hands over the right code, Eva gives it the **same sign-in token** every browser and phone uses. Anyone who opens the link, or pastes the code, first and within those 10 minutes is signed in. Treat both like a password while they are on screen, and send them to nobody.
- On a home network the address is plain `http://`: what the browser and Eva send, the sign-in token included, is not encrypted on that network. Use it only on a network you trust. A VPN or an `https://` address encrypts it.
- There is one sign-in token for the whole install. **Sign out** in a browser removes the token from that browser. To take access away from a browser you can no longer reach, change the token ([Maintenance](maintenance.md#rotating-eva_api_bearer_token)); every browser and phone then signs in again. There is no way to sign out one device from the server.
- Only a person can hand out a link: when Eva itself started `eva connect` (a worker, a chat command or a check), it refuses.
- Eva writes `browser_paired` and the browser's name (such as "Firefox on Linux") to its audit trail. The token and the code are never written to a log.
- The browser gets the same access as the web interface on the server itself, no more. Raising the safety level stays at the computer Eva runs on; a browser can only lower it. See [Safety](safety.md#who-may-change-it).

For the command's options see [Commands](commands.md#eva-connect); for the routes behind it see [Newer API](api-newer.md#phone-pairing).
