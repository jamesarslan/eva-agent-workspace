Quick install (unpack, enter the folder, and run the installer):
  Linux/macOS: tar -xzf eva-<version>-<os>-<arch>.tar.gz && cd eva-<version>-<os>-<arch> && ./install.sh
  Windows:     Expand-Archive eva-<version>-windows-x86_64.zip . ; cd eva-<version>-windows-x86_64 ; .\install.ps1
This verifies SHA256SUMS, copies eva, eva-d, wb, and eva-evals to your user bin folder, and keeps replaced files as *.previous.
It never uses root, downloads nothing, and leaves your data folder alone. Run eva setup using the exact command the installer prints.

This bundle contains the agent for the terminal too. If you installed that agent alone before, remove that copy: the installer says how.

Say what is wrong. Eva works on it until your own test passes, or tells you that it still fails. The model can run on your own computer.

This archive holds a background service (eva-d) with the web interface, a command-line tool (eva), a workbench runner (wb), and an evaluation runner (eva-evals). Your settings and chats stay in your data folder. A hosted model gets your words and the files she reads. Web search sends its words to DuckDuckGo, Parallel, Keenable or Exa; eva settings set web.search off turns it off.

THIRD-PARTY-NOTICES.txt lists the third-party Rust packages built into these programs, with their licence texts. Eva itself is under the licence in LICENSE.

First five minutes after unpacking:

1. Unpack the archive and move into the unpacked folder:
     Linux/macOS: tar -xzf eva-<version>-<os>-<arch>.tar.gz && cd eva-<version>-<os>-<arch>
     Windows:     Expand-Archive eva-<version>-windows-x86_64.zip . ; cd eva-<version>-windows-x86_64
2. Install the binaries into your personal bin folder (add --dry-run or -DryRun to preview first; use --bin-dir/-BinDir or --uninstall/-Uninstall as needed):
     Linux/macOS: ./install.sh
     Windows:     .\install.ps1
   On Windows you can run the exact setup command printed by the installer immediately. Adding the folder to PATH is optional.
   If you already have Eva and want a clean trial, see "Installing beside another Eva" below before running setup.
3. Preview and run first-time setup (creates your owner-only data folder, writes eva.toml, generates a sign-in token, and registers a per-user start-up unit):
     eva setup --dry-run
     eva setup
   Pass --no-autostart if you prefer to start eva-d yourself. Setup keeps existing files in EVA_HOME.
   On Windows, follow the PowerShell commands printed by setup for the remaining steps.
4. Check that the background service is running:
     eva service status
   (If it is not running yet, start it with: eva service start. If you passed --no-autostart, start eva-d by hand using the exact command line printed by eva setup.)
5. Open the web interface in your browser:
     eva open
   The first time, this also signs your browser in.
6. For another browser, copy your sign-in token to the clipboard and paste it there:
     eva setup token --copy
7. Optionally pick a use-case pack (local model runner, model, and starter kits) or check your computer:
     eva packs
     eva doctor

Measuring a model server:
  eva-evals runs the built-in tasks through Eva's harness against a model server and writes a report:
    eva-evals run --base-url http://127.0.0.1:1234/v1 --model <model>

Data folder location:
  Eva finds the data folder of an install through the EVA_HOME environment variable, or the default ~/.eva-runtime when EVA_HOME is not set. The installer only writes its own install records (.eva-installed-files and .eva-install-meta) into the bin folder; eva itself never writes into the bin folder.

Installing beside another Eva:
  To install a second copy of Eva without disturbing an existing one, pick a separate bin folder and a separate EVA_HOME data folder, and skip registering a second start-up unit:
    ./install.sh --bin-dir ~/eva-test/bin
    EVA_HOME=~/eva-test/data ~/eva-test/bin/eva setup --no-autostart
  Windows PowerShell, from the unpacked folder:
    $env:EVA_HOME = "$HOME\eva-test\data"
    .\install.ps1 -BinDir "$HOME\eva-test\bin"
    & "$HOME\eva-test\bin\eva.exe" setup --no-autostart
    & "$HOME\eva-test\bin\eva.exe" shortcut
  Leave the original Eva running during setup so the new copy picks a free port. If both are stopped, assign a different loopback port to the new copy in eva.toml before creating its shortcut.
  When you later uninstall that second copy, pass the same --bin-dir and EVA_HOME so the uninstaller checks the right data folder and leaves the other Eva alone:
    EVA_HOME=~/eva-test/data ./install.sh --bin-dir ~/eva-test/bin --uninstall

macOS note: macOS marks files downloaded in a browser as quarantined and will refuse to run them until that mark is cleared. The installer clears that mark on the copies it installs; if you run Eva straight from this unpacked folder instead, clear it here first with:
  xattr -dr com.apple.quarantine .

If you prefer to run directly from this unpacked folder without running the install script, use bin/eva setup and bin/eva open (or bin\eva.exe on Windows).
