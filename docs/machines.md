# Machines

Eva can attach other computers over SSH so you can check whether they are reachable, inspect their key exchange protection, and forward local ports to remote model servers.

All SSH operations rely on the OpenSSH client already installed on your computer (`eva-machines`). Eva does not implement its own SSH protocol or cryptography.

## Adding a machine

Save a remote computer under a short name (pass `--port <PORT>` if SSH does not use the default port):

```sh
eva machines add workstation user@192.0.2.10
```

```text
Saved machine workstation (user@192.0.2.10).
```

List saved machines:

```sh
eva machines
```

```text
workstation  user@192.0.2.10  port: default  os: unchecked  require-pq: off  forwards: 0   last check: never checked
```

## Pairing SSH keys and accepting the host key

Generate a dedicated Ed25519 key for Eva (stored under your `EVA_HOME` data folder) and print the command to install its public key on the remote computer:

```sh
eva machines pair workstation
```

`eva machines pair` prints an `ssh` command for you to run yourself so you can verify and accept the remote host key interactively before Eva connects unattended.

## Checking a machine

Test the connection and report the remote operating system and negotiated SSH key exchange algorithm:

```sh
eva machines check workstation
```

You can also click **Check now** on any card in the **Machines** view of the web interface.

## Post-quantum hybrid key exchange

When OpenSSH connects, Eva parses the negotiated key exchange algorithm from OpenSSH's output. If the negotiated algorithm is one of OpenSSH's hybrid post-quantum key exchanges:

- `mlkem768x25519-sha256`
- `sntrup761x25519-sha512`

Eva reports the connection as protected against future quantum computers.

To require hybrid post-quantum key exchange for a specific machine:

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

If `require-pq` is `on` for that machine, `eva machines forward` adds `-o KexAlgorithms=mlkem768x25519-sha256,sntrup761x25519-sha512` so OpenSSH refuses to connect unless the remote host negotiates a hybrid post-quantum key exchange.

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

## Removing a machine

Remove a saved machine and end any Eva-started forwards for it:

```sh
eva machines remove workstation
```

Without a terminal and without `--yes`, Eva exits with failure code `2`:

```text
This command needs an answer and there is no terminal; pass --yes to remove the saved machine without asking.
```

Pass `--yes` to remove without asking:

```sh
eva machines remove workstation --yes
```

```text
Removed saved machine workstation (user@192.0.2.10).
Your own SSH settings, keys, and known_hosts stay untouched.
```
