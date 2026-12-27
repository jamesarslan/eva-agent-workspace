#!/bin/sh
# Install a .deb or .rpm in a throwaway container, start Eva from it, and remove it again.
# It needs no network:
#   docker run --rm -v "$PWD:/eva:ro" debian:12 sh /eva/deploy/packaging/linux/check.sh /eva/target/dist/eva_1.2.3_amd64.deb
set -euf

package=$1
# Container images leave documentation out, unless a package is installed with it by name.
case "$package" in
    *.deb) install="dpkg --path-include=/usr/share/doc/eva/* -i" remove="dpkg -r eva" list="dpkg -L eva" ;;
    *.rpm) install="rpm -i" remove="rpm -e eva" list="rpm -ql eva" ;;
    *) echo "Give a .deb or an .rpm." >&2; exit 2 ;;
esac

if [ "$(id -u)" != 0 ] || [ -e /usr/bin/eva ]; then
    echo "Run this as root in a container without Eva." >&2
    exit 2
fi

$install "$package"
for program in eva eva-d eva-evals; do
    "/usr/bin/$program" --version
done
/usr/bin/wb --version
for file in applications/eva.desktop icons/hicolor/192x192/apps/eva.png icons/hicolor/512x512/apps/eva.png doc/eva/copyright doc/eva/THIRD-PARTY-NOTICES.txt; do
    test -s "/usr/share/$file"
done
test -s /usr/lib/systemd/user/eva-d.service
$list > /tmp/eva-files

# What the menu entry does. A stand-in for the browser writes down what it should open.
export HOME=/tmp/person
unset EVA_HOME
data="$HOME/.eva-runtime"
mkdir -p "$HOME"
printf '#!/bin/sh\necho "$@" >> /tmp/opened\n' > /usr/local/bin/google-chrome
chmod +x /usr/local/bin/google-chrome
opens() {
    sleep 1
    grep -q -- "--app=http://127.0.0.1:4310/app/$1" /tmp/opened || { cat /tmp/opened; echo "Did not open: $1" >&2; exit 1; }
    rm /tmp/opened
}
eva open --app --start
test -s "$data/eva.toml"
opens '#pair='
eva open --app --page '#/routines?routine=r-1'
opens '#pair=[0-9a-f]*&go=%23%2Froutines%3Froutine%3Dr-1$'
eva service status --json | grep -q '"running": *true'
set +f
for process in /proc/[0-9]*; do
    if [ "$(readlink "$process/exe")" = /usr/bin/eva-d ]; then kill "${process#/proc/}"; fi
done

$remove
while read -r file; do
    case "$file" in
        */eva | */eva-* | */wb | */eva.* | */THIRD-PARTY-NOTICES.txt)
            if [ -e "$file" ]; then echo "Left behind: $file" >&2; exit 1; fi ;;
    esac
done < /tmp/eva-files
test -s "$data/eva.toml"
echo "Installed, started and removed: $package"
