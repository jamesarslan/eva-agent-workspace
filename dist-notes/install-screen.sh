#!/bin/sh
# Invoked explicitly by Eva's page Computers over a verified SSH connection.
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
# A Mac uses Eva's own small browser, which the first screen asks for.
case "$platform" in macos*) browser=yes ;; esac
for bin in /usr/bin/google-chrome-stable /usr/bin/google-chrome /usr/bin/chromium /usr/bin/chromium-browser; do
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
    printf 'eva-screen-v3 %s %s %s %s %s %s %s %s\n' "$platform" "$browser" "$desktop" "$distribution" "$flags" "$1" "$2" "$3"
}
# Wait for a program that ends by itself. One that does not is stopped.
finish() {
    ( sleep 5; kill -9 "$1" ) </dev/null >/dev/null 2>&1 &
    guard=$!
    wait "$1" 2>/dev/null || true
    kill "$guard" 2>/dev/null || true
}
# "eva-d 0.24.1" gives 0.24.1. Anything else gives none.
version_of() {
    told=$(
        "$1" --version </dev/null 2>/dev/null &
        finish $!
    )
    told=${told#eva-d }
    case "$told" in ''|*[!0-9.]*) told=none;; esac
    [ "${#told}" -le 20 ] || told=none
    printf '%s' "$told"
}
# Which language the helper speaks for screens: a number, or 0 when it does not say. The
# question is no valid start, so an older helper refuses it and ends. It opens no browser. An Eva
# before 0.24 has no helper in it and is not asked at all.
language_of() {
    case "$2" in ''|none|0.?.*|0.1?.*|0.2[0-3].*) printf 0; return;; esac
    said=$(
        "$1" screen-host 2>/dev/null <<'ASK' &
{"ask":"language"}
ASK
        finish $!
    )
    said=$(printf '%s' "$said" | sed -n 's/^{.*"language":\([0-9][0-9]*\).*}$/\1/p' | head -c 4)
    printf '%s' "${said:-0}"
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
    # Somebody else put this one there. It is only asked for its version.
    if [ "$state" = other ] && [ -x "$dir/eva-d" ]; then version=$(version_of "$dir/eva-d"); fi
}
identify_helper
if [ "$1" = check ]; then
    language=0
    if [ -x "$dir/eva-d" ]; then language=$(language_of "$dir/eva-d" "$version"); fi
    summary "$state" "$version" "$language"
    exit 0
fi
# install PLATFORM VERSION SHA256 PREVIOUS keep|replace LANGUAGE
# "replace" is the owner's yes for a helper that Eva did not install.
allowed() {
    case "$1:$state" in replace:other|keep:missing|keep:installed) ;; *) return 1;; esac
    [ "$version" = "$2" ]
}
[ "$1" = install ] && [ "$2" = "$platform" ] && allowed "$6" "$5" || exit 23
case "$7" in ''|*[!0-9]*) exit 23;; esac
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
# Only a helper that this Eva can talk to takes the place of the one that is there.
[ "$(language_of "$tmp/eva-d" "$3")" = "$7" ] || exit 26
printf 'eva-screen-v1 %s\n' "$hash" > "$tmp/.eva-screen"
# A second desktop may have installed the helper while the archive was in transit.
mkdir "$dir/.setup-lock" || exit 23
trap 'rmdir "$dir/.setup-lock"; cleanup' EXIT
identify_helper
allowed "$6" "$5" || exit 23
if [ "$state" = other ] && [ -e "$dir/eva-d" ]; then
    # One copy of the old file stays beside the new one. An earlier copy is never written over.
    old="$dir/eva-d.old"
    n=2
    while [ -e "$old" ] || [ -L "$old" ]; do old="$dir/eva-d.old-$n"; n=$((n + 1)); done
    ln "$dir/eva-d" "$old" 2>/dev/null || cp -p "$dir/eva-d" "$old"
fi
for file in LICENSE THIRD-PARTY-NOTICES.txt VERSION .eva-screen eva-d; do
    mv -f "$tmp/$file" "$dir/$file"
done
summary installed "$3" "$7"
