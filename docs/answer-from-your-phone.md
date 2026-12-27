# Answer from your phone

**Use it when** work runs on your computer and you are not there. The browser of the phone is enough.

On the computer where Eva runs:

```sh
eva setup --server
```

It lets Eva listen in your network, restarts her and prints a link. No link there? Then `eva connect` makes one. Open it on your phone, switch on **Stay signed in on this browser**, and press **Connect this browser**:

```text
Open this link in the browser on your other computer:
  Same network  http://192.0.2.10:4310/app/#pair=<code>
…
The link and the code work once and for 10 minutes.
✓ Safari on iPhone is connected.
```

Without **Stay signed in** the phone forgets you when the tab closes. For another phone or browser later, `eva connect` makes a new link.

## What you see

Tap **Chats**. What waits for you stands on top, under **Needs you**. Tap it, and the question opens:

```text
Install prettier?
npm install --save-dev prettier

Allow once   Allow this kind for the session   Deny
```

After **Allow once** the work goes on. Now you can write on, for example "Then show me the first ten lines of src/receipt.js." It waits until she is ready for it. **New chat** starts something new.

From a phone Eva asks before each change and each command, also when the chat says **Accept edits** or **Smart**.

## When it goes differently

**You are not in the same network.** Use Tailscale on both, then take the link that says **VPN**. An address with `https://` works as well: [Eva on a server](server.md).

**The link does not open.** The phone is in another Wi-Fi, for example the one for guests, or the firewall of the computer blocks the port. [What to check](server.md#when-the-link-does-not-open).

**"Allow everything for this session" is missing.** That one only counts at the computer itself.

**A home network is `http://`,** so the way is not encrypted. Do this in a network that you trust, not in a café.

## Next

- [Leave a long job running](leave-a-long-job.md)
- [Eva on a server](server.md)
