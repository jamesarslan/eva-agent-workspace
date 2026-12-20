# Add OMP or Pi to Eva

Eva Native is built in. OMP and Pi are optional programs that run on the
computer hosting Eva. You can try the offline checks before installing either
agent or connecting an account.

1. In **First steps → Choose an agent** or **Models → Agents & Defaults**, open
   **Set up OMP or Pi**. If both are already available, open **OMP and Pi detected**.
2. Expand one agent. Eva shows a release for the host computer, even if you are
   looking at Eva from your phone. Download on the host. The button goes to the
   official GitHub release. Compare the downloaded file’s SHA-256 with the
   value under **File name and SHA-256** before opening it. Stop if they differ
   or the operating system blocks the file.
3. Use an existing installation when possible. For a fresh install, follow the
   locations below. Keep your existing files intact.
4. Choose **Recheck**. An executable found at a supported location can appear
   immediately. If you changed the service’s PATH or an override, restart Eva
   so it picks up the new environment.
5. Choose the agent and a [model connection](model-connections.md) or
   [supported sign-in](agent-sign-ins.md). Detection does not verify a version,
   an account or a model response. When Models loads presets it can ask OMP
   for its version and help text. Simultaneous requests share this check.
   Eva reuses the result for up to 30 seconds if the executable is unchanged.
   Saved presets, model connections and permissions are read on every request.
   API clients can use `GET /api/local/presets?fresh=1` to repeat the check.

## Files and folders

Use the home folder of the account running Eva. For a trial, use **home** next
to the trial’s **data** folder, in place of `~` or `%USERPROFILE%`. Each trial
starts with a fresh home. A download stays on the computer where you opened
the link. Eva does not copy files to another computer.

| Host | OMP executable | Pi executable |
|---|---|---|
| macOS or Linux | `~/.local/bin/omp` | `~/.pi/agent/bin/pi` |
| Windows | `%USERPROFILE%\.local\bin\omp.exe` | `%USERPROFILE%\.pi\agent\bin\pi.exe` |

- **OMP** is a single executable. Rename the downloaded file and place it
  at the indicated path.
- **Pi** includes native libraries and other resources. Extract the entire
  archive. Place the contents of the folder containing the executable in
  the indicated `bin` folder. Keep the subfolders intact.
- **macOS** can hide folders starting with a dot. In Finder press
  Shift + Command + period to show them. To create missing folders in a
  regular installation, run `mkdir -p ~/.local/bin ~/.pi/agent/bin`.
  For a trial, open Terminal at the trial’s **home** folder and run
  `mkdir -p .local/bin .pi/agent/bin` there. To add execute permission to
  the verified file, type `chmod u+x` followed by a space in Terminal, drag
  in the executable and press Return. Keep macOS security checks enabled.
- **Linux**, including Fedora, lets you enable execute permission from the
  file’s properties. The Linux releases target glibc. A musl build of Eva
  offers the separate OMP musl file and omits the Pi download.
- **Windows** supports a standalone `omp.exe` or `pi.exe` for shared models.
  With the [official Pi installer](https://pi.dev/), keep the managed files in
  `%USERPROFILE%\.pi\agent`. Eva checks the active release and starts its CLI
  with Node.js directly. Other command shortcuts cannot use shared models.
  [Pi’s Bash commands](https://github.com/earendil-works/pi/blob/v1.10.0/packages/coding-agent/docs/windows.md)
  normally use Git Bash. Pi Chat on Windows uses a saved API connection.

An existing executable on PATH can take priority over a home folder.
For a regular installation you can pin a full executable path with
`WB_OMP_BIN` or `WB_PI_BIN` in Eva’s environment. A broken override needs
correction before another installation can be selected. A trial clears
these overrides. Never transfer an existing agent profile or credentials
into a trial to make the executable detectable.

## Which release?

The guide points to [OMP 19.6.1](https://github.com/can1357/oh-my-pi/releases/tag/v19.6.1)
and [Pi 1.10.0](https://github.com/earendil-works/pi/releases/tag/v1.10.0).
The standalone releases include their runtimes. Pi sign-in on macOS and Linux
requires exactly 1.10.0. The downloads range from about 303 to 331 MB for OMP
and 48 to 62 MB for Pi, depending on platform and processor. Allow extra space
for extracted files. These are links to third-party releases. Eva does not
silently install or update either program.
