## Install

Download the archive for your system and `SHA256SUMS` from the files below.

| System | Archive |
|---|---|
| Linux x86_64 | `eva-@VERSION@-linux-x86_64.tar.gz` |
| Linux arm64 | `eva-@VERSION@-linux-aarch64.tar.gz` |
| macOS, Apple silicon | `eva-@VERSION@-macos-aarch64.tar.gz` |
| macOS, Intel | `eva-@VERSION@-macos-x86_64.tar.gz` |
| Windows x86_64 | `eva-@VERSION@-windows-x86_64.zip` |

Check the download against `SHA256SUMS`, which lists the SHA-256 of every archive (each archive also has its own `.sha256` file):

```sh
# Linux
sha256sum --check --ignore-missing SHA256SUMS
# macOS
shasum -a 256 --check --ignore-missing SHA256SUMS
```

```powershell
# Windows (PowerShell): compare this with the line for the archive in SHA256SUMS
(Get-FileHash eva-@VERSION@-windows-x86_64.zip -Algorithm SHA256).Hash
```

Then unpack it and run the install script:

```sh
# Linux or macOS (use the name of the archive you downloaded)
tar -xzf eva-@VERSION@-linux-x86_64.tar.gz
cd eva-@VERSION@-linux-x86_64
./install.sh
```

Follow the installer's PATH instructions, then run `eva setup` and `eva service status`. If the service is stopped, run `eva service start`. Open Eva with `eva open`.

```powershell
# Windows (PowerShell)
Expand-Archive eva-@VERSION@-windows-x86_64.zip .
cd eva-@VERSION@-windows-x86_64
.\install.ps1
```

On Windows, run the setup command printed by the installer. Then follow the start and open commands shown by setup.

The install script checks the `SHA256SUMS` inside the bundle, copies `eva`, `eva-d`, `wb` and `eva-evals` into your own bin folder, never uses `sudo` and downloads nothing. The bundles are not code-signed or notarized; on macOS, `install.sh` clears the download quarantine mark on the copies it installs.

**Container image** (linux/amd64 and linux/arm64):

```sh
docker pull ghcr.io/@REPO@:@VERSION@
```

Next steps: [First steps](https://github.com/@REPO@/blob/v@VERSION@/docs/first-steps.md) · [Documentation](https://github.com/@REPO@/blob/v@VERSION@/docs/README.md) · [Hosting with Docker](https://github.com/@REPO@/blob/v@VERSION@/docs/hosting.md)
