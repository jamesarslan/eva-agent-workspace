## Install

Download the file for your computer and [check its SHA-256](https://github.com/@REPO@/releases/download/v@VERSION@/SHA256SUMS) before opening it.

| System | File |
|---|---|
| Windows (x64) | `Eva-@VERSION@-windows-x86_64-setup.exe` |
| Mac with Apple silicon | `Eva-@VERSION@-macos-aarch64.dmg` |
| Mac with Intel | `Eva-@VERSION@-macos-x86_64.dmg` |
| Debian 12, Ubuntu 22.04 or later | `eva_@VERSION@_amd64.deb` or `eva_@VERSION@_arm64.deb` |
| Fedora 36 or later | `eva-@VERSION@-1.x86_64.rpm` or `eva-@VERSION@-1.aarch64.rpm` |

**Windows** may say "Windows protected your PC", because these files carry no certificate yet. Choose **More info**, then **Run anyway**. **macOS** says that it could not check Eva. Open **System Settings → Privacy & Security** and choose **Open Anyway**.

On Linux, install the package in a terminal and open **Eva** from the applications:

```sh
sudo apt install ./eva_@VERSION@_amd64.deb      # Debian, Ubuntu
sudo dnf install ./eva-@VERSION@-1.x86_64.rpm   # Fedora
```

The release also includes a [Homebrew formula](https://github.com/@REPO@/releases/download/v@VERSION@/eva.rb), a [Scoop manifest](https://github.com/@REPO@/releases/download/v@VERSION@/eva.json) and a [WinGet manifest](https://github.com/@REPO@/releases/download/v@VERSION@/winget-eva.yaml). These files come directly from this release. [Using them](https://github.com/@REPO@/blob/v@VERSION@/docs/hosting.md#native-installers--packages)

Download `SHA256SUMS` into the same folder to check an installer, archive or package file.

```sh
sha256sum --check --ignore-missing SHA256SUMS          # Linux
shasum -a 256 --check --ignore-missing SHA256SUMS      # macOS
```

```powershell
(Get-FileHash Eva-@VERSION@-windows-x86_64-setup.exe -Algorithm SHA256).Hash   # Windows
```

<details>
<summary>Install from an archive in a terminal</summary>

| System | Archive |
|---|---|
| Linux x86_64 | `eva-@VERSION@-linux-x86_64.tar.gz` |
| Linux arm64 | `eva-@VERSION@-linux-aarch64.tar.gz` |
| macOS, Apple silicon | `eva-@VERSION@-macos-aarch64.tar.gz` |
| macOS, Intel | `eva-@VERSION@-macos-x86_64.tar.gz` |
| Windows x86_64 | `eva-@VERSION@-windows-x86_64.zip` |

```sh
# Linux or macOS (use the name of the archive you downloaded)
tar -xzf eva-@VERSION@-linux-x86_64.tar.gz
cd eva-@VERSION@-linux-x86_64
./install.sh
```

```powershell
# Windows (PowerShell)
Expand-Archive eva-@VERSION@-windows-x86_64.zip .
cd eva-@VERSION@-windows-x86_64
.\install.ps1
```

Follow the PATH instructions, then run `eva setup` and `eva open`. The install script checks the `SHA256SUMS` inside the bundle, copies the programs into your own bin folder, never uses `sudo` and downloads nothing. On macOS it clears the download quarantine mark on the copies it installs.

</details>

**Container image** (linux/amd64 and linux/arm64):

```sh
docker pull ghcr.io/@REPO@:@VERSION@
```

Next steps: [First steps](https://github.com/@REPO@/blob/v@VERSION@/docs/first-steps.md) · [Documentation](https://github.com/@REPO@/blob/v@VERSION@/docs/README.md) · [Hosting with Docker](https://github.com/@REPO@/blob/v@VERSION@/docs/hosting.md)
