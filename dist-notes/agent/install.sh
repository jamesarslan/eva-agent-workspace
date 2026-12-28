#!/bin/sh
# Installs the command-line agent `eva` for your own account, on macOS and Linux.
#
#   curl -fsSL https://raw.githubusercontent.com/@REPOSITORY@/main/install.sh | sh
#
# It downloads one archive from the releases of @REPOSITORY@, compares its SHA-256 checksum, puts
# the files into ~/.local/share/eva-agent and a link to the program into ~/.local/bin. It asks for
# no administrator, changes no shell settings and starts nothing.
#
# Remove it again:           sh ~/.local/share/eva-agent/uninstall.sh
# Remove chats and keys too: sh ~/.local/share/eva-agent/uninstall.sh --all
#
# Settings (environment):
#   EVA_VERSION       a version such as 0.28.2 instead of the newest one
#   EVA_BIN_DIR       where the link goes, instead of ~/.local/bin
#   EVA_AGENT_DIR     where the files go, instead of ~/.local/share/eva-agent
#   EVA_DOWNLOAD_URL  a folder with the archives, for a mirror
set -eu

say() { printf '%s\n' "$*"; }
stop() { printf 'Eva was not installed. %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
# The folder without links on its way, also when it does not exist yet.
real() {
    there=$1 rest=
    while [ ! -d "$there" ]; do
        rest=/$(basename -- "$there")$rest
        there=$(dirname -- "$there")
    done
    there=$(CDPATH='' cd -- "$there" && pwd -P)
    printf '%s\n' "${there%/}$rest"
}

main() {
    [ -n "${HOME:-}" ] || stop "HOME is not set."
    bin_dir=${EVA_BIN_DIR:-${HOME%/}/.local/bin}
    agent_dir=${EVA_AGENT_DIR:-${HOME%/}/.local/share/eva-agent}
    case "$bin_dir$agent_dir" in *'
'*) stop "A folder has a line break in its name." ;; esac
    case "$bin_dir" in /?*) ;; *) stop "EVA_BIN_DIR must begin with /." ;; esac
    case "$agent_dir" in /?*) ;; *) stop "EVA_AGENT_DIR must begin with /." ;; esac
    bin_dir=${bin_dir%/}
    agent_dir=$(real "$agent_dir")
    [ "$(real "$bin_dir")" != "$agent_dir" ] || stop "EVA_BIN_DIR and EVA_AGENT_DIR must be two folders."

    case "$(uname -s)" in
        Darwin) system=macos ;;
        Linux) system=linux ;;
        *) stop "This script knows macOS and Linux. For Windows there is install.ps1." ;;
    esac
    case "$(uname -m)" in
        x86_64 | amd64) processor=x86_64 ;;
        arm64 | aarch64) processor=aarch64 ;;
        *) stop "There is no ready program for the processor $(uname -m). Build it: cargo build --release --locked -p eva-cli" ;;
    esac

    # The whole Eva has a program with the same name, and this agent is in it already.
    link=$bin_dir/eva
    if [ -e "$link" ] || [ -L "$link" ]; then
        [ "$(readlink "$link" 2>/dev/null)" = "$agent_dir/eva" ] ||
            stop "There is another program at $link. If it is Eva, you have this agent already: type eva in a folder. Otherwise choose another folder with EVA_BIN_DIR."
    fi
    other=$(command -v eva 2>/dev/null || :)
    if [ -n "$other" ] && [ "$(real "$(dirname -- "$other")")" != "$(real "$bin_dir")" ]; then
        [ -n "${EVA_BIN_DIR:-}" ] ||
            stop "There is another program named eva at $other. If it is Eva, you have this agent already. To install beside it, choose a folder with EVA_BIN_DIR."
    fi
    if [ -e "$agent_dir" ] && [ ! -f "$agent_dir/uninstall.sh" ] && [ -n "$(ls -A "$agent_dir" 2>/dev/null)" ]; then
        stop "$agent_dir holds other files. Choose another folder with EVA_AGENT_DIR."
    fi

    if have curl; then
        fetch() { curl -fsSL --retry 2 -o "$2" "$1" && [ -s "$2" ]; }
    elif have wget; then
        fetch() { wget -q -O "$2" "$1" && [ -s "$2" ]; }
    else
        stop "It needs curl or wget."
    fi
    if have sha256sum; then
        sum() { sha256sum "$1" | cut -d ' ' -f 1; }
    elif have shasum; then
        sum() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
    else
        stop "It needs sha256sum or shasum to check the download."
    fi

    releases=https://github.com/@REPOSITORY@/releases
    if [ -n "${EVA_DOWNLOAD_URL:-}" ]; then
        from=$EVA_DOWNLOAD_URL
    elif [ -n "${EVA_VERSION:-}" ]; then
        from=$releases/download/v${EVA_VERSION#v}
    else
        from=$releases/latest/download
    fi
    archive=eva-agent-$system-$processor.tar.gz

    work=$(mktemp -d "${TMPDIR:-/tmp}/eva-agent.XXXXXX")
    trap 'rm -rf "${work:?}"' EXIT
    trap 'exit 1' HUP INT TERM
    say "Downloading $from/$archive"
    fetch "$from/$archive" "$work/$archive" || stop "The archive could not be downloaded. Is there a release yet? Look at $releases"
    fetch "$from/$archive.sha256" "$work/sum" || stop "The checksum could not be downloaded."
    wanted=$(cut -d ' ' -f 1 <"$work/sum")
    [ "${#wanted}" -eq 64 ] || stop "The checksum file is not a checksum."
    [ "$(sum "$work/$archive")" = "$wanted" ] || stop "The download is damaged or was changed: its checksum is another one."

    mkdir "$work/new"
    tar -xzf "$work/$archive" -C "$work/new"
    for file in eva uninstall.sh LICENSE THIRD-PARTY-NOTICES.txt; do
        [ -f "$work/new/$file" ] && [ ! -L "$work/new/$file" ] || stop "The archive has no $file."
    done
    chmod 755 "$work/new/eva"
    version=$("$work/new/eva" --version 2>/dev/null) || stop "The program does not run on this system."

    # What was made is written down, so that removing it leaves no empty folder behind.
    made=
    for folder in "$bin_dir" "$agent_dir"; do
        while [ ! -d "$folder" ]; do
            made="$made$folder
"
            folder=$(dirname "$folder")
        done
        [ -w "$folder" ] || stop "Your account may not write to $folder."
    done
    [ -f "$agent_dir/made" ] && made=$(cat "$agent_dir/made")
    mkdir -p "$bin_dir" "$agent_dir" || stop "A folder could not be made."
    for file in eva uninstall.sh LICENSE THIRD-PARTY-NOTICES.txt; do
        # A new file and a rename: an eva that is open now goes on with its old one.
        cp "$work/new/$file" "$agent_dir/.$file.new"
        mv -f "$agent_dir/.$file.new" "$agent_dir/$file"
    done
    printf '%s\n' "$link" >"$agent_dir/link"
    printf '%s\n' "$made" >"$agent_dir/made"
    ln -sfn "$agent_dir/eva" "$link"

    say "Installed $version: $link"
    case ":$PATH:" in
        *":$bin_dir:"* | *":$bin_dir/:"*) say "Go to a project and type: eva" ;;
        *)
            say "$bin_dir is not in your PATH yet. For this terminal:"
            # In single quotes nothing in the name of the folder means anything to the shell.
            quoted=$(printf '%s\n' "$bin_dir" | sed "s/'/'\\\\''/g")
            say "  export PATH='$quoted':\"\$PATH\""
            say "To keep it, add that line to your shell's settings. Then go to a project and type: eva"
            ;;
    esac
}

# Everything stands in a function, so that a download that breaks off runs nothing.
main "$@"
