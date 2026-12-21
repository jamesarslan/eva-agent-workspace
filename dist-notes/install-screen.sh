#!/bin/sh
# Invoked explicitly by Eva's Machines panel over a verified SSH connection.
# Input for install mode is the matching public release archive on stdin.
set -eu
umask 077
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
case "$HOME" in /*) ;; *) exit 20;; esac
[ "$HOME" != / ] || exit 20
case "$(uname -s):$(uname -m)" in
    Linux:x86_64) platform=linux-x86_64 ;;
    Linux:aarch64|Linux:arm64) platform=linux-aarch64 ;;
    Darwin:x86_64) platform=macos-x86_64 ;;
    Darwin:arm64) platform=macos-aarch64 ;;
    *) exit 21 ;;
esac
for path in "$HOME/.local" "$HOME/.local/lib" "$HOME/.local/lib/eva" "$HOME/.local/lib/eva/screen" "$HOME/.local/share" "$HOME/.local/share/eva-screens"; do
    [ ! -L "$path" ] || exit 22
done
dir="$HOME/.local/lib/eva/screen"
check_hash() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum < "$1" | awk '{print $1}'
    else
        shasum -a 256 < "$1" | awk '{print $1}'
    fi
}
browser=no
for bin in /usr/bin/google-chrome-stable /usr/bin/google-chrome /usr/bin/chromium /usr/bin/chromium-browser \
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    "/Applications/Chromium.app/Contents/MacOS/Chromium" \
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"; do
    if [ -x "$bin" ]; then browser=yes; break; fi
done
desktop=no
if [ "$browser" = yes ] && [ -x /usr/bin/Xvfb ] && [ -x /usr/bin/xauth ] && [ -x /usr/bin/dbus-run-session ] &&
    { [ -x /usr/bin/xfwm4 ] || [ -x /usr/bin/openbox ]; }; then desktop=yes; fi
# Static, permission-light inventory. No SSH inspection of personal folders.
can_create() {
    parent="$1"
    while [ ! -e "$parent" ]; do
        [ "$parent" != "$HOME" ] || return 1
        parent=${parent%/*}
    done
    [ -d "$parent" ] && [ -x "$parent" ] && [ -w "$parent" ]
}
summary() {
    distribution=other
    if [ -x /usr/bin/dnf ]; then distribution=fedora
    elif [ -x /usr/bin/apt-get ]; then distribution=debian
    fi
    flags=
    for item in Xvfb xauth dbus-run-session xfwm4 openbox thunar xfce4-terminal; do
        if [ -x "/usr/bin/$item" ]; then flags=${flags}1; else flags=${flags}0; fi
    done
    for where in "$dir" "$HOME/.local/share/eva-screens"; do
        if can_create "$where"; then flags=${flags}1; else flags=${flags}0; fi
    done
    printf 'eva-screen-v2 %s %s %s %s %s %s %s\n' "$platform" "$browser" "$desktop" "$distribution" "$flags" "$1" "$2"
}
identify_helper() {
    state=missing
    version=none
    for file in eva-d LICENSE THIRD-PARTY-NOTICES.txt VERSION .eva-screen; do
        if [ -L "$dir/$file" ] || { [ -e "$dir/$file" ] && [ ! -f "$dir/$file" ]; }; then exit 22; fi
        if [ -e "$dir/$file" ]; then state=other; fi
    done
    if [ -x "$dir/eva-d" ] && [ -f "$dir/.eva-screen" ] && [ -f "$dir/VERSION" ]; then
        actual=$(check_hash "$dir/eva-d")
        if [ -n "$actual" ] && [ "eva-screen-v1 $actual" = "$(head -c 100 "$dir/.eva-screen")" ]; then
            version=$(head -c 40 "$dir/VERSION")
            case "$version" in ''|*[!0-9.]*) exit 22;; esac
            state=installed
        fi
    fi
}
identify_helper
if [ "$1" = check ]; then
    summary "$state" "$version"
    exit 0
fi
[ "$1" = install ] && [ "$state" != other ] && [ "$2" = "$platform" ] && [ "$version" = "$5" ] || exit 23
case "$3" in ''|*[!0-9.]*) exit 23;; esac
case "$4" in ''|*[!a-f0-9]*) exit 23;; esac
[ "${#4}" = 64 ] || exit 23
mkdir -p "$dir" "$HOME/.local/share/eva-screens"
tmp=$(mktemp -d "$dir/.incoming.XXXXXXXX")
cleanup() {
    rm -f "$tmp/release" "$tmp/eva-d" "$tmp/LICENSE" "$tmp/THIRD-PARTY-NOTICES.txt" "$tmp/VERSION" "$tmp/.eva-screen"
    rmdir "$tmp"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
cat > "$tmp/release"
[ "$(check_hash "$tmp/release")" = "$4" ] || exit 24
prefix="eva-$3-$platform"
for file in bin/eva-d LICENSE THIRD-PARTY-NOTICES.txt VERSION; do
    tar -xOzf "$tmp/release" "$prefix/$file" > "$tmp/${file##*/}"
    [ -s "$tmp/${file##*/}" ] || exit 25
done
[ "$(cat "$tmp/VERSION")" = "$3" ] || exit 25
chmod 700 "$tmp/eva-d"
hash=$(check_hash "$tmp/eva-d")
[ -n "$hash" ] || exit 25
printf 'eva-screen-v1 %s\n' "$hash" > "$tmp/.eva-screen"
# A second desktop may have installed the helper while the archive was in transit.
mkdir "$dir/.setup-lock" || exit 23
trap 'rmdir "$dir/.setup-lock"; cleanup' EXIT
identify_helper
[ "$state" != other ] && [ "$version" = "$5" ] || exit 23
for file in LICENSE THIRD-PARTY-NOTICES.txt VERSION .eva-screen eva-d; do
    mv -f "$tmp/$file" "$dir/$file"
done
summary installed "$3"
